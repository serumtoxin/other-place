use std::collections::{BinaryHeap, VecDeque};
use std::cmp::Reverse;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError};
use openh264::decoder::{Decoder, DecoderConfig, Flush};
use openh264::formats::YUVSource;
use openh264::OpenH264API;
use parking_lot::{Condvar, Mutex};

use crate::hw::{self, HwDecoder as _};
use crate::{Packet, Shared};

const UNWATCHED_AFTER: Duration = Duration::from_secs(1);

const SKIP_WHEN_LATE: f64 = 0.5;

pub const MIN_TEXTURE_SIZE: usize = 1024;

pub enum FrameData {
    Bgra { buffer_width: u32, buffer_height: u32, bgra: Vec<u8> },
    #[cfg(target_os = "macos")]
    Surface(crate::surface::PixelBuffer),
    #[cfg(target_os = "windows")]
    Surface(crate::mf::SharedFrame),
    #[cfg(target_os = "linux")]
    Surface(crate::vaapi::DmabufFrame),
}

pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub pts: f64,
    pub data: FrameData,
}

impl std::fmt::Debug for VideoFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoFrame")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("pts", &self.pts)
            .finish()
    }
}

pub struct FrameQueue {
    frames: Mutex<VecDeque<(u64, VideoFrame)>>,
    space: Condvar,
    capacity: usize,
    last_take: Mutex<Instant>,
}

impl FrameQueue {
    pub fn new(capacity: usize) -> Self {
        Self {
            frames: Mutex::new(VecDeque::new()),
            space: Condvar::new(),
            capacity,
            last_take: Mutex::new(Instant::now()),
        }
    }

    pub fn clear(&self) {
        self.frames.lock().clear();
        self.space.notify_all();
    }

    pub fn len(&self) -> usize {
        self.frames.lock().len()
    }

    pub fn first_pts(&self) -> Option<f64> {
        self.frames.lock().front().map(|(_, f)| f.pts)
    }

    pub fn watched(&self) -> bool {
        self.last_take.lock().elapsed() < UNWATCHED_AFTER
    }

    pub fn touch(&self) {
        *self.last_take.lock() = Instant::now();
    }

    fn push(&self, shared: &Shared, epoch: u64, frame: VideoFrame) -> bool {
        let mut q = self.frames.lock();
        while q.len() >= self.capacity {
            if shared.generation() != epoch || shared.stopped() {
                return false;
            }
            if shared.clock.is_running() && !self.watched() {
                q.pop_front();
                continue;
            }
            self.space.wait_for(&mut q, Duration::from_millis(100));
        }
        if shared.generation() != epoch {
            return false;
        }
        let pos = q.iter().rposition(|(_, f)| f.pts <= frame.pts).map(|i| i + 1).unwrap_or(0);
        q.insert(pos, (epoch, frame));
        true
    }

    pub fn pop_due(&self, epoch: u64, t: f64) -> (Option<VideoFrame>, u32) {
        self.touch();
        let mut q = self.frames.lock();
        let before = q.len();
        let mut out = None;
        let mut dropped = 0;
        while let Some((g, f)) = q.front() {
            if *g != epoch {
                q.pop_front();
                continue;
            }
            if f.pts <= t + 0.004 {
                if out.is_some() {
                    dropped += 1;
                }
                out = q.pop_front().map(|(_, f)| f);
            } else {
                break;
            }
        }
        if q.len() < before {
            self.space.notify_all();
        }
        (out, dropped)
    }
}

fn new_decoder() -> anyhow::Result<Decoder> {
    let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
    Ok(Decoder::with_api_config(OpenH264API::from_source(), config)?)
}

const MAX_HELD: usize = 1200;

pub fn run_video_decoder(shared: Arc<Shared>, rx: Receiver<Packet>) {
    let mut dec = Decoding::new();
    let mut held: VecDeque<Packet> = VecDeque::new();
    loop {
        let pkt = if held.is_empty() {
            match rx.recv() {
                Ok(p) => Some(p),
                Err(_) => break,
            }
        } else {
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(p) => Some(p),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        };
        if shared.stopped() {
            break;
        }
        let epoch = shared.generation();
        if held.front().is_some_and(|p| p.epoch != epoch) {
            held.clear();
        }
        let pkt = pkt.filter(|p| p.epoch == epoch);
        if shared.clock.is_running() && !shared.frames.watched() {
            if dec.current_gen != epoch || !dec.waiting_for_key {
                if dec.current_gen == epoch {
                    log::debug!("video not shown: holding it until it is");
                }
                dec.reset(epoch);
            }
            if let Some(p) = pkt {
                hold(&mut held, p, shared.clock.now());
            }
            continue;
        }
        if !held.is_empty() {
            let now = shared.clock.now();
            for p in held.drain(..) {
                let catch_up = p.pts <= now;
                if !dec.packet(&shared, p, catch_up) {
                    return;
                }
            }
        }
        if let Some(p) = pkt {
            if !dec.packet(&shared, p, false) {
                return;
            }
        }
    }
}

fn hold(held: &mut VecDeque<Packet>, pkt: Packet, now: f64) {
    if held.is_empty() && !pkt.key {
        return;
    }
    held.push_back(pkt);
    if let Some(i) = held.iter().rposition(|p| p.key && p.pts <= now) {
        held.drain(..i);
    }
    while held.len() > MAX_HELD {
        held.pop_front();
        while held.front().is_some_and(|p| !p.key) {
            held.pop_front();
        }
    }
}

struct Decoding {
    decoder: Option<Decoder>,
    current_gen: u64,
    waiting_for_key: bool,
    pending: BinaryHeap<Reverse<OrderedF64>>,
    #[cfg(target_os = "macos")]
    surface_pool: Option<crate::surface::SurfacePool>,
    hw: Option<hw::Platform>,
    hw_ok: bool,
    hw_failures: u32,
}

impl Decoding {
    fn new() -> Self {
        Self {
            decoder: None,
            current_gen: u64::MAX,
            waiting_for_key: true,
            pending: BinaryHeap::new(),
            #[cfg(target_os = "macos")]
            surface_pool: None,
            hw: (hw::Platform::AVAILABLE && std::env::var("OTHER_PLACE_SOFTWARE_DECODE").is_err() && hw::Platform::usable())
                .then(hw::Platform::new),
            hw_ok: false,
            hw_failures: 0,
        }
    }

    fn reset(&mut self, epoch: u64) {
        self.current_gen = epoch;
        self.pending.clear();
        self.waiting_for_key = true;
        if self.hw.is_some() {
            self.hw = Some(hw::Platform::new());
        }
        if self.decoder.is_some() {
            match new_decoder() {
                Ok(d) => self.decoder = Some(d),
                Err(e) => log::error!("decoder reset failed: {e}"),
            }
        }
    }

    fn packet(&mut self, shared: &Shared, pkt: Packet, catch_up: bool) -> bool {
        let epoch = pkt.epoch;
        let running = shared.clock.is_running();
        let now = if running { shared.clock.now() } else { f64::NEG_INFINITY };
        let on_time_from = (now - SKIP_WHEN_LATE).max(shared.video_skip_until() - 0.001);
        let behind = !catch_up && pkt.pts < on_time_from;
        if pkt.epoch != self.current_gen || (behind && !self.waiting_for_key) {
            if pkt.epoch == self.current_gen {
                log::debug!("video {:.2}s behind: skipping to the next keyframe", now - pkt.pts);
            }
            self.reset(pkt.epoch);
        }
        if self.waiting_for_key {
            if !pkt.key || (!catch_up && pkt.pts < on_time_from.max(now - 0.15)) {
                if running {
                    shared.stats.lock().dropped_frames += 1;
                }
                return true;
            }
            self.waiting_for_key = false;
        }

        if let Some(dec) = self.hw.as_mut() {
            let gpu = shared.gpu_frames.load(std::sync::atomic::Ordering::Relaxed);
            dec.set_gpu_frames((gpu != 0).then_some(gpu));
            match dec.decode(&pkt.data, pkt.pts) {
                Ok(frames) => {
                    if dec.is_ready() {
                        self.hw_ok = true;
                        self.hw_failures = 0;
                    } else if pkt.key {
                        self.hw_failures += 1;
                    }
                    for f in frames {
                        if f.pts < shared.min_pts() - 0.001 {
                            continue;
                        }
                        if shared.clock.is_running() && f.pts < shared.clock.now() - 0.25 {
                            shared.stats.lock().dropped_frames += 1;
                            continue;
                        }
                        {
                            let mut stats = shared.stats.lock();
                            stats.video_size = Some((f.width, f.height));
                            stats.decoded_frames += 1;
                            stats.decoder = Some(dec.describe());
                        }
                        let frame = VideoFrame { width: f.width, height: f.height, pts: f.pts, data: f.data };
                        if !shared.frames.push(shared, epoch, frame) && shared.stopped() {
                            return false;
                        }
                        shared.notify_frame();
                    }
                }
                Err(e) => {
                    log::debug!("{}: {e}", hw::Platform::NAME);
                    shared.stats.lock().decode_errors += 1;
                    self.hw_failures += 1;
                }
            }
            if self.hw_failures > 20 && !self.hw_ok {
                log::warn!("{} unavailable, falling back to software decoding (openh264)", hw::Platform::NAME);
                self.hw = None;
                self.waiting_for_key = true;
            }
            return true;
        }

        self.pending.push(Reverse(OrderedF64(pkt.pts)));
        while self.pending.len() > 32 {
            self.pending.pop();
        }

        if self.decoder.is_none() {
            match new_decoder() {
                Ok(d) => self.decoder = Some(d),
                Err(e) => {
                    shared.set_error(format!("failed to create H.264 decoder: {e}"));
                    return false;
                }
            }
        }
        let Some(dec) = self.decoder.as_mut() else { return true };
        let decoded = match dec.decode(&pkt.data) {
            Ok(d) => d,
            Err(e) => {
                log::debug!("h264 decode error: {e}");
                shared.stats.lock().decode_errors += 1;
                return true;
            }
        };
        let Some(yuv) = decoded else { return true };
        let Some(Reverse(OrderedF64(pts))) = self.pending.pop() else { return true };

        if pts < shared.min_pts() - 0.001 {
            return true;
        }
        if shared.clock.is_running() && pts < shared.clock.now() - 0.25 {
            shared.stats.lock().dropped_frames += 1;
            return true;
        }

        let (w, h) = yuv.dimensions();
        let data = {
            #[cfg(target_os = "macos")]
            {
                let (ys, us, _vs) = yuv.strides();
                if self.surface_pool.as_ref().is_none_or(|p| !p.matches(w, h)) {
                    self.surface_pool = crate::surface::SurfacePool::new(w, h);
                }
                match self.surface_pool.as_ref().and_then(|p| p.fill(yuv.y(), ys, yuv.u(), yuv.v(), us)) {
                    Some(pb) => FrameData::Surface(pb),
                    None => {
                        log::warn!("failed to create pixel buffer");
                        return true;
                    }
                }
            }
            #[cfg(not(target_os = "macos"))]
            {
                match to_bgra(&yuv, w, h) {
                    Some(d) => d,
                    None => return true,
                }
            }
        };
        {
            let mut stats = shared.stats.lock();
            stats.video_size = Some((w as u32, h as u32));
            stats.decoded_frames += 1;
            stats.decoder = Some("openh264 (software)");
        }
        let frame = VideoFrame { width: w as u32, height: h as u32, pts, data };
        if !shared.frames.push(shared, epoch, frame) && shared.stopped() {
            return false;
        }
        shared.notify_frame();
        true
    }
}

#[allow(dead_code)]
fn to_bgra(yuv: &openh264::decoder::DecodedYUV<'_>, w: usize, h: usize) -> Option<FrameData> {
    let (ys, us, vs) = yuv.strides();
    let bw = w.max(MIN_TEXTURE_SIZE);
    let bh = h.max(MIN_TEXTURE_SIZE);
    let mut bgra = vec![0u8; bw * bh * 4];
    let image = yuv::YuvPlanarImage {
        y_plane: yuv.y(),
        y_stride: ys as u32,
        u_plane: yuv.u(),
        u_stride: us as u32,
        v_plane: yuv.v(),
        v_stride: vs as u32,
        width: w as u32,
        height: h as u32,
    };
    let matrix = if h >= 720 { yuv::YuvStandardMatrix::Bt709 } else { yuv::YuvStandardMatrix::Bt601 };
    if let Err(e) = yuv::yuv420_to_bgra(&image, &mut bgra, (bw * 4) as u32, yuv::YuvRange::Limited, matrix) {
        log::warn!("yuv conversion failed: {e:?}");
        return None;
    }
    Some(FrameData::Bgra { buffer_width: bw as u32, buffer_height: bh as u32, bgra })
}

#[allow(dead_code)]
pub(crate) fn nv12_to_bgra(y: &[u8], y_stride: usize, uv: &[u8], uv_stride: usize, w: usize, h: usize) -> Option<FrameData> {
    let bw = w.max(MIN_TEXTURE_SIZE);
    let bh = h.max(MIN_TEXTURE_SIZE);
    let mut bgra = vec![0u8; bw * bh * 4];
    let image = yuv::YuvBiPlanarImage {
        y_plane: y,
        y_stride: y_stride as u32,
        uv_plane: uv,
        uv_stride: uv_stride as u32,
        width: w as u32,
        height: h as u32,
    };
    let matrix = if h >= 720 { yuv::YuvStandardMatrix::Bt709 } else { yuv::YuvStandardMatrix::Bt601 };
    if let Err(e) = yuv::yuv_nv12_to_bgra(
        &image,
        &mut bgra,
        (bw * 4) as u32,
        yuv::YuvRange::Limited,
        matrix,
        yuv::YuvConversionMode::Balanced,
    ) {
        log::warn!("yuv conversion failed: {e:?}");
        return None;
    }
    Some(FrameData::Bgra { buffer_width: bw as u32, buffer_height: bh as u32, bgra })
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
struct OrderedF64(f64);
impl Eq for OrderedF64 {}
impl Ord for OrderedF64 {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(pts: f64) -> VideoFrame {
        VideoFrame { width: 1, height: 1, pts, data: FrameData::Bgra { buffer_width: 1, buffer_height: 1, bgra: vec![0; 4] } }
    }

    fn packets(from: f64, to: f64) -> impl Iterator<Item = Packet> {
        let n = ((to - from) * 60.).round() as usize;
        (0..n).map(move |i| {
            let pts = from + i as f64 / 60.;
            Packet { epoch: 0, pts, data: Vec::new(), key: (pts * 60.).round() as usize % 120 == 0, audio_config: None }
        })
    }

    #[test]
    fn held_video_starts_at_the_newest_due_keyframe() {
        let mut held = VecDeque::new();
        for p in packets(1.0, 2.0) {
            hold(&mut held, p, 0.0);
        }
        assert!(held.is_empty());
        for p in packets(2.0, 7.0) {
            let now = p.pts - 2.5;
            hold(&mut held, p, now);
        }
        let first = held.front().unwrap();
        assert!(first.key && first.pts == 4.0, "held from {} (key {})", first.pts, first.key);
        assert!((held.back().unwrap().pts - (7.0 - 1. / 60.)).abs() < 1e-9);

        for p in packets(7.0, 60.0) {
            hold(&mut held, p, f64::NEG_INFINITY);
        }
        assert!(held.len() <= MAX_HELD);
        assert!(held.front().unwrap().key);
    }

    #[test]
    fn full_queue_doesnt_wait_for_a_display_that_stopped_drawing() {
        let player = crate::Player::new(Default::default());
        let shared = player.shared.clone();
        shared.clock.start();
        *shared.frames.last_take.lock() = Instant::now() - UNWATCHED_AFTER * 2;
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let s = shared.clone();
        std::thread::spawn(move || {
            let epoch = s.generation();
            let pushed = (0..10).all(|i| s.frames.push(&s, epoch, frame(i as f64)));
            done_tx.send(pushed).ok();
        });
        assert_eq!(done_rx.recv_timeout(Duration::from_secs(2)), Ok(true), "the decoder waited for a display that isn't drawing");
        assert_eq!(shared.frames.len(), shared.frames.capacity);
        assert_eq!(shared.frames.first_pts(), Some((10 - shared.frames.capacity) as f64));
    }

    #[test]
    fn full_queue_waits_while_watched() {
        let player = crate::Player::new(Default::default());
        let shared = player.shared.clone();
        shared.clock.start();
        shared.frames.touch();
        let capacity = shared.frames.capacity;
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let s = shared.clone();
        std::thread::spawn(move || {
            let epoch = s.generation();
            for i in 0..=capacity {
                s.frames.touch();
                s.frames.push(&s, epoch, frame(1000.0 + i as f64));
            }
            done_tx.send(()).ok();
        });
        assert!(done_rx.recv_timeout(Duration::from_millis(300)).is_err(), "a full queue didn't hold the decoder back");
        assert_eq!(shared.frames.len(), capacity);
        shared.frames.clear();
    }
}
