pub mod access;
pub mod dsp;
pub mod fmp4;
pub mod adblock;
mod hw;
#[cfg(target_os = "windows")]
mod mf;
#[cfg(target_os = "linux")]
mod vaapi;
mod audio;
mod clock;
pub mod hls;
mod source;
#[cfg(target_os = "macos")]
pub mod surface;
#[cfg(target_os = "macos")]
mod vt;
pub mod ts;
mod video;

use std::collections::VecDeque;
use std::sync::{Arc, LazyLock, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::StreamTrait;
use crossbeam_channel::{Receiver, Sender, bounded};
use parking_lot::Mutex;

pub use adblock::AdStatus;
use audio::AudioQueue;
use clock::Clock;
pub use video::{FrameData, VideoFrame};
#[cfg(target_os = "windows")]
pub use mf::SharedFrame;
#[cfg(target_os = "linux")]
pub use vaapi::{Dmabuf, DmabufFrame, DmabufPlane};
use video::FrameQueue;

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Live { channel: String },
    Vod { id: String, start: f64 },
    Clip { slug: String, start: f64 },
}

impl Source {
    pub fn is_live(&self) -> bool {
        matches!(self, Source::Live { .. })
    }

    fn with_start(&self, t: f64) -> Source {
        match self {
            Source::Live { channel } => Source::Live { channel: channel.clone() },
            Source::Vod { id, .. } => Source::Vod { id: id.clone(), start: t },
            Source::Clip { slug, .. } => Source::Clip { slug: slug.clone(), start: t },
        }
    }

    fn start(&self) -> f64 {
        match self {
            Source::Live { .. } => 0.0,
            Source::Vod { start, .. } | Source::Clip { start, .. } => *start,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    Idle,
    Loading,
    Buffering,
    Playing,
    Paused,
    Ended,
    Error,
}

#[derive(Clone, Debug)]
pub struct Status {
    pub state: PlaybackState,
    pub error: Option<String>,
    pub is_live: bool,
    pub position: f64,
    pub duration: Option<f64>,
    pub buffered: f64,
    pub qualities: Vec<String>,
    pub quality: Option<String>,
    pub ads: AdStatus,
    pub latency: Option<f64>,
    pub video_size: Option<(u32, u32)>,
    pub dropped_frames: u64,
    pub decoded_frames: u64,
    pub decoder: Option<&'static str>,
    pub volume: f32,
    pub muted: bool,
    pub muted_segments: Arc<[(f64, f64)]>,
}

impl Status {
    pub fn muted_segment_at(&self, pos: f64) -> Option<(f64, f64)> {
        self.muted_segments.iter().copied().find(|&(a, b)| pos >= a && pos < b)
    }

    pub fn is_in_muted_segment(&self) -> bool {
        self.muted_segment_at(self.position).is_some()
    }
}

#[derive(Clone, Debug)]
pub struct PlayerOptions {
    pub adblock: bool,
    pub low_latency: bool,
    pub volume: f32,
    pub auth: Vec<access::PlaybackAuth>,
}

impl Default for PlayerOptions {
    fn default() -> Self {
        Self { adblock: true, low_latency: true, volume: 0.8, auth: Vec::new() }
    }
}

const LIVE_EDGE_BUFFER: f64 = 1.2;
const LIVE_CATCH_UP_THRESHOLD: f64 = 3.0;
const LIVE_EDGE_SLACK: f64 = 4.0;
const LIVE_EDGE_MIN_BUFFER: f64 = 0.5;
const KEYFRAMES_KEPT: usize = 16;

pub struct Packet {
    pub epoch: u64,
    pub pts: f64,
    pub data: Vec<u8>,
    pub key: bool,
    pub audio_config: Option<Arc<[u8]>>,
}

#[derive(Default)]
struct Stats {
    video_size: Option<(u32, u32)>,
    dropped_frames: u64,
    decoded_frames: u64,
    decode_errors: u64,
    audio_underruns: u64,
    decoder: Option<&'static str>,
}

#[derive(Default)]
struct SessionFlags {
    saw_video: AtomicBool,
    saw_audio: AtomicBool,
    source_ended: AtomicBool,
}

impl SessionFlags {
    fn reset(&self) {
        self.saw_video.store(false, Ordering::SeqCst);
        self.saw_audio.store(false, Ordering::SeqCst);
        self.source_ended.store(false, Ordering::SeqCst);
    }
}

struct Info {
    state: PlaybackState,
    error: Option<String>,
    duration: Option<f64>,
    muted_segments: Arc<[(f64, f64)]>,
    qualities: Vec<String>,
    quality: Option<String>,
    ads: AdStatus,
    pdt_anchor: Option<f64>,
    buffered_until: f64,
    waiting_since: Instant,
    paused_at: Option<Instant>,
}

pub(crate) struct Shared {
    generation: AtomicU64,
    min_pts_bits: AtomicU64,
    stopped: AtomicBool,
    catch_up: AtomicBool,
    live_jump: AtomicBool,
    pub(crate) audio_unavailable: AtomicBool,
    pub(crate) volume: AtomicU32,
    pub(crate) muted: AtomicBool,
    pub(crate) normalize: std::sync::atomic::AtomicU8,
    pub(crate) clock: Clock,
    pub(crate) frames: FrameQueue,
    pub(crate) audio: AudioQueue,
    pub(crate) stats: Mutex<Stats>,
    pub(crate) session_flags: SessionFlags,
    info: Mutex<Info>,
    download_cache: Mutex<Option<(String, Arc<Vec<u8>>)>>,
    pub(crate) vod_cache: Mutex<Option<source::VodCache>>,
    frame_notify: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    keyframes: Mutex<VecDeque<f64>>,
    video_skip_until_bits: AtomicU64,
    pub(crate) gpu_frames: AtomicU64,
}

impl Shared {
    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    pub(crate) fn video_skip_until(&self) -> f64 {
        f64::from_bits(self.video_skip_until_bits.load(Ordering::SeqCst))
    }

    pub(crate) fn note_keyframe(&self, pts: f64) {
        let mut keys = self.keyframes.lock();
        if keys.len() >= KEYFRAMES_KEPT {
            keys.pop_front();
        }
        keys.push_back(pts);
    }

    fn reset_skips(&self) {
        self.keyframes.lock().clear();
        self.video_skip_until_bits.store(f64::NEG_INFINITY.to_bits(), Ordering::SeqCst);
    }

    pub(crate) fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    pub(crate) fn min_pts(&self) -> f64 {
        f64::from_bits(self.min_pts_bits.load(Ordering::SeqCst))
    }

    pub(crate) fn set_error(&self, e: String) {
        log::error!("player error: {e}");
        let mut info = self.info.lock();
        info.state = PlaybackState::Error;
        info.error = Some(e);
    }

    pub(crate) fn notify_frame(&self) {
        let cb = self.frame_notify.lock().clone();
        if let Some(cb) = cb {
            cb();
        }
    }

    pub(crate) fn set_qualities(&self, variants: &[hls::Variant], current: &str) {
        let mut sorted: Vec<&hls::Variant> = variants.iter().collect();
        sorted.sort_by_key(|v| {
            let (w, h) = v.resolution.unwrap_or((0, 0));
            let fps = v.frame_rate.unwrap_or(0.0).round() as u32;
            (v.is_audio_only(), std::cmp::Reverse((h, w, fps, v.bandwidth)))
        });
        self.set_quality_names(sorted.iter().map(|v| v.name.clone()).collect(), current);
    }

    pub(crate) fn set_quality_names(&self, names: Vec<String>, current: &str) {
        let mut info = self.info.lock();
        info.qualities = names;
        info.quality = Some(current.to_string());
    }

    pub(crate) fn set_ad_status(&self, ads: AdStatus) {
        self.info.lock().ads = ads;
    }

    pub(crate) fn set_duration(&self, d: Option<f64>) {
        self.info.lock().duration = d;
    }

    pub(crate) fn set_muted_segments(&self, ranges: Arc<[(f64, f64)]>) {
        self.info.lock().muted_segments = ranges;
    }

    pub(crate) fn set_pdt_anchor(&self, anchor: f64) {
        self.info.lock().pdt_anchor = Some(anchor);
    }

    pub(crate) fn set_buffered_until(&self, t: f64) {
        let mut info = self.info.lock();
        info.buffered_until = info.buffered_until.max(t);
    }

    pub(crate) fn live_latency(&self) -> Option<f64> {
        let anchor = self.info.lock().pdt_anchor?;
        Some(latency_at(anchor, self.clock.now()))
    }

    pub(crate) fn skip_to_live_edge(&self, keep: f64) -> bool {
        let epoch = self.generation();
        let until = self.info.lock().buffered_until;
        let now = self.clock.now();
        let target = if self.session_flags.saw_video.load(Ordering::SeqCst) {
            let keys = self.keyframes.lock();
            let usable = |k: &&f64| **k > now + 0.5 && **k <= until - LIVE_EDGE_MIN_BUFFER;
            keys.iter().filter(usable).filter(|k| **k <= until - keep).last().or_else(|| keys.iter().find(usable)).copied()
        } else {
            Some(until - keep)
        };
        let Some(target) = target.filter(|t| *t > now + 0.5) else { return false };
        if let Some(lag) = self.live_latency() {
            if target - now > lag + 1.0 {
                return false;
            }
            if lag - (target - now) > LIVE_EDGE_SLACK {
                self.live_jump.store(true, Ordering::SeqCst);
                return false;
            }
        }
        log::info!("catching up to live edge: skipping {:.1}s", target - now);
        self.video_skip_until_bits.store(target.to_bits(), Ordering::SeqCst);
        self.audio.discard_before(epoch, target);
        if self.clock.is_running() {
            self.clock.start_at(target);
        } else {
            self.clock.reset(target, true);
        }
        true
    }

    pub(crate) fn cached_download(
        &self,
        url: &str,
        fetch: impl FnOnce() -> anyhow::Result<Vec<u8>>,
    ) -> anyhow::Result<Arc<Vec<u8>>> {
        let key = url.split('?').next().unwrap_or(url).to_string();
        if let Some((k, data)) = self.download_cache.lock().as_ref() {
            if *k == key {
                return Ok(data.clone());
            }
        }
        let data = Arc::new(fetch()?);
        *self.download_cache.lock() = Some((key, data.clone()));
        Ok(data)
    }
}

struct Session {
    source: Source,
    cancel: Arc<AtomicBool>,
    _thread: Option<JoinHandle<()>>,
}

struct Workers {
    video_tx: Sender<Packet>,
    audio_tx: Sender<Packet>,
    client: reqwest::blocking::Client,
    controller: std::thread::Thread,
}

pub struct Player {
    shared: Arc<Shared>,
    workers: OnceLock<Workers>,
    session: Mutex<Option<Session>>,
    options: Mutex<PlayerOptions>,
    preferred_quality: Mutex<Option<String>>,
    device_id: String,
    behind_since: Mutex<Option<Instant>>,
    last_live_restart: Mutex<Option<Instant>>,
}

impl Player {
    pub fn new(options: PlayerOptions) -> Self {
        let shared = Arc::new(Shared {
            generation: AtomicU64::new(0),
            min_pts_bits: AtomicU64::new(f64::NEG_INFINITY.to_bits()),
            stopped: AtomicBool::new(false),
            catch_up: AtomicBool::new(false),
            live_jump: AtomicBool::new(false),
            audio_unavailable: AtomicBool::new(false),
            volume: AtomicU32::new(options.volume.to_bits()),
            normalize: std::sync::atomic::AtomicU8::new(0),
            muted: AtomicBool::new(false),
            clock: Clock::new(),
            frames: FrameQueue::new(if cfg!(target_os = "macos") { 4 } else { 3 }),
            audio: AudioQueue::new(),
            stats: Mutex::new(Stats::default()),
            session_flags: SessionFlags::default(),
            info: Mutex::new(Info {
                state: PlaybackState::Idle,
                error: None,
                duration: None,
                muted_segments: Arc::from([]),
                qualities: Vec::new(),
                quality: None,
                ads: AdStatus::default(),
                pdt_anchor: None,
                buffered_until: 0.0,
                waiting_since: Instant::now(),
                paused_at: None,
            }),
            download_cache: Mutex::new(None),
            vod_cache: Mutex::new(None),
            frame_notify: Mutex::new(None),
            keyframes: Mutex::new(VecDeque::new()),
            video_skip_until_bits: AtomicU64::new(f64::NEG_INFINITY.to_bits()),
            gpu_frames: AtomicU64::new(0),
        });

        Self {
            shared,
            workers: OnceLock::new(),
            session: Mutex::new(None),
            options: Mutex::new(options),
            preferred_quality: Mutex::new(None),
            device_id: access::random_device_id(),
            behind_since: Mutex::new(None),
            last_live_restart: Mutex::new(None),
        }
    }

    fn workers(&self) -> &Workers {
        self.workers.get_or_init(|| {
            let (video_tx, video_rx): (Sender<Packet>, Receiver<Packet>) = bounded(2400);
            let (audio_tx, audio_rx): (Sender<Packet>, Receiver<Packet>) = bounded(2400);
            let s = self.shared.clone();
            spawn("video-decode", move || video::run_video_decoder(s, video_rx));
            let s = self.shared.clone();
            spawn("audio-decode", move || audio::run_audio_decoder(s, audio_rx));
            let s = self.shared.clone();
            let controller = spawn("player-sync", move || run_controller(s)).thread().clone();
            Workers { video_tx, audio_tx, client: access::http_client(), controller }
        })
    }

    fn wake(&self) {
        if let Some(w) = self.workers.get() {
            w.controller.unpark();
        }
    }

    pub fn set_frame_notify(&self, f: impl Fn() + Send + Sync + 'static) {
        *self.shared.frame_notify.lock() = Some(Arc::new(f));
    }

    pub fn set_gpu_frames(&self, device: Option<u64>) {
        static DISABLED: LazyLock<bool> =
            LazyLock::new(|| std::env::var_os("OTHER_PLACE_NO_GPU_FRAMES").is_some_and(|v| v != "0"));
        let device = if *DISABLED { 0 } else { device.unwrap_or(0) };
        self.shared.gpu_frames.store(device, Ordering::Relaxed);
    }

    pub fn set_options(&self, options: PlayerOptions) {
        self.shared.volume.store(options.volume.to_bits(), Ordering::SeqCst);
        *self.options.lock() = options;
    }

    pub fn set_preferred_quality(&self, quality: Option<String>) {
        *self.preferred_quality.lock() = quality;
    }

    pub fn source(&self) -> Option<Source> {
        self.session.lock().as_ref().map(|s| s.source.clone())
    }

    pub fn open(&self, source: Source) {
        let start = source.start();
        self.start_session(source, start);
    }

    fn start_session(&self, source: Source, start: f64) {
        let mut session = self.session.lock();
        let same_vod = matches!(
            (session.as_ref().map(|s: &Session| &s.source), &source),
            (Some(Source::Vod { id: a, .. }), Source::Vod { id: b, .. }) if a == b
        );
        if let Some(old) = session.take() {
            old.cancel.store(true, Ordering::SeqCst);
        }
        let epoch = self.shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.shared.min_pts_bits.store(
            if source.is_live() { f64::NEG_INFINITY } else { start }.to_bits(),
            Ordering::SeqCst,
        );
        self.shared.frames.clear();
        self.shared.audio.clear();
        self.shared.session_flags.reset();
        self.shared.reset_skips();
        self.shared.clock.reset(start, false);
        if source.is_live() {
            self.shared.clock.set_speed(1.0);
        }
        {
            let mut info = self.shared.info.lock();
            info.state = PlaybackState::Loading;
            info.error = None;
            info.ads = AdStatus::default();
            info.pdt_anchor = None;
            info.buffered_until = start;
            info.waiting_since = Instant::now();
            info.paused_at = None;
            if !same_vod {
                info.duration = None;
                info.muted_segments = Arc::from([]);
            }
        }
        *self.shared.stats.lock() = Stats::default();

        let workers = self.workers();
        let cancel = Arc::new(AtomicBool::new(false));
        let ctx = source::SourceCtx {
            shared: self.shared.clone(),
            epoch,
            cancel: cancel.clone(),
            video_tx: workers.video_tx.clone(),
            audio_tx: workers.audio_tx.clone(),
            client: workers.client.clone(),
            device_id: self.device_id.clone(),
            auth: self.options.lock().auth.clone(),
        };
        let options = self.options.lock().clone();
        let _ = options.low_latency;
        self.shared.catch_up.store(source.is_live(), Ordering::SeqCst);
        let quality = self.preferred_quality.lock().clone();
        let src = source.clone();
        let thread = try_spawn("player-source", move || {
            let result = match &src {
                Source::Live { channel } => source::run_live(
                    &ctx,
                    &source::LiveOptions {
                        channel: channel.clone(),
                        quality,
                        adblock: options.adblock,
                        low_latency: options.low_latency,
                    },
                ),
                Source::Vod { id, .. } => source::run_vod(
                    &ctx,
                    &source::VodOptions { vod_id: id.clone(), start, quality },
                ),
                Source::Clip { slug, .. } => source::run_clip(
                    &ctx,
                    &source::ClipOptions { slug: slug.clone(), start, quality },
                ),
            };
            if ctx.shared.generation() != ctx.epoch {
                return;
            }
            match result {
                Ok(()) => ctx.shared.session_flags.source_ended.store(true, Ordering::SeqCst),
                Err(e) => {
                    if !ctx.cancelled() {
                        ctx.shared.set_error(format!("{e:#}"));
                    }
                }
            }
        });
        *session = Some(Session { source, cancel, _thread: thread });
        workers.controller.unpark();
    }

    pub fn stop(&self) {
        if let Some(old) = self.session.lock().take() {
            old.cancel.store(true, Ordering::SeqCst);
        }
        self.shared.generation.fetch_add(1, Ordering::SeqCst);
        self.shared.frames.clear();
        self.shared.audio.clear();
        self.shared.reset_skips();
        self.shared.clock.reset(0.0, false);
        let mut info = self.shared.info.lock();
        info.state = PlaybackState::Idle;
        info.error = None;
        info.qualities.clear();
        info.quality = None;
        info.duration = None;
        info.muted_segments = Arc::from([]);
        info.ads = AdStatus::default();
        drop(info);
        self.wake();
    }

    pub fn pause(&self) {
        let mut info = self.shared.info.lock();
        if matches!(info.state, PlaybackState::Playing | PlaybackState::Buffering | PlaybackState::Loading) {
            info.state = PlaybackState::Paused;
            info.paused_at = Some(Instant::now());
            drop(info);
            self.shared.clock.pause();
            self.wake();
        }
    }

    pub fn resume(&self) {
        let (state, paused_at) = {
            let info = self.shared.info.lock();
            (info.state, info.paused_at)
        };
        match state {
            PlaybackState::Paused => {
                let source = self.source();
                if let (Some(src @ Source::Live { .. }), Some(at)) = (source, paused_at) {
                    if at.elapsed() > Duration::from_secs(2) {
                        self.open(src);
                        return;
                    }
                }
                let mut info = self.shared.info.lock();
                info.state = PlaybackState::Buffering;
                info.waiting_since = Instant::now();
                info.paused_at = None;
                drop(info);
                self.wake();
            }
            PlaybackState::Ended | PlaybackState::Error => {
                if let Some(src) = self.source() {
                    let start = if matches!(state, PlaybackState::Ended) { 0.0 } else { self.shared.clock.now() };
                    self.start_session(src.with_start(start), start);
                }
            }
            _ => {}
        }
    }

    pub fn toggle_pause(&self) {
        if self.shared.info.lock().state == PlaybackState::Paused
            || matches!(self.shared.info.lock().state, PlaybackState::Ended)
        {
            self.resume();
        } else {
            self.pause();
        }
    }

    pub fn seek(&self, t: f64) {
        let Some(src) = self.source() else { return };
        if src.is_live() {
            return;
        }
        let duration = self.shared.info.lock().duration;
        let t = t.max(0.0).min(duration.map(|d| (d - 0.5).max(0.0)).unwrap_or(f64::MAX));
        self.start_session(src.with_start(t), t);
    }

    pub fn seek_relative(&self, delta: f64) {
        let pos = self.shared.clock.now();
        self.seek(pos + delta);
    }

    pub fn set_volume(&self, v: f32) {
        let v = v.clamp(0.0, 1.0);
        self.shared.volume.store(v.to_bits(), Ordering::SeqCst);
        self.options.lock().volume = v;
    }

    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::SeqCst);
    }

    pub fn set_speed(&self, speed: f64) {
        let live = self.source().is_some_and(|s| s.is_live());
        let speed = if live { 1.0 } else { speed.clamp(0.25, 4.0) };
        self.shared.clock.set_speed(speed);
    }

    pub fn speed(&self) -> f64 {
        self.shared.clock.speed()
    }

    pub fn set_normalize(&self, mode: u8) {
        self.shared.normalize.store(mode, Ordering::SeqCst);
    }

    pub fn set_quality(&self, name: &str) {
        *self.preferred_quality.lock() = Some(name.to_string());
        if let Some(src) = self.source() {
            let pos = self.shared.clock.now();
            let start = if src.is_live() { 0.0 } else { pos };
            self.start_session(src.with_start(start), start);
        }
    }

    pub fn maintain_live_edge(&self) {
        let Some(src) = self.source().filter(|s| s.is_live()) else { return };
        let status = self.status();
        let behind = status.latency.unwrap_or(0.0);
        let mut since = self.behind_since.lock();
        if status.state != PlaybackState::Playing || status.ads.showing_ad || behind < 7.0 {
            *since = None;
            self.shared.live_jump.store(false, Ordering::SeqCst);
            return;
        }
        let started = *since.get_or_insert_with(Instant::now);
        let requested = self.shared.live_jump.load(Ordering::SeqCst);
        if started.elapsed() < Duration::from_secs(4) && !requested {
            return;
        }
        *since = None;
        drop(since);
        if self.shared.skip_to_live_edge(LIVE_EDGE_BUFFER) {
            return;
        }
        let mut last = self.last_live_restart.lock();
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(15)) {
            return;
        }
        *last = Some(Instant::now());
        drop(last);
        self.shared.live_jump.store(false, Ordering::SeqCst);
        log::info!("{behind:.1}s behind live: jumping to the live edge");
        self.start_session(src, 0.0);
    }

    pub fn displaying(&self) {
        self.shared.frames.touch();
    }

    pub fn next_frame_in(&self) -> Option<Duration> {
        if !self.shared.clock.is_running() {
            return None;
        }
        let next = self.shared.frames.first_pts()?;
        let speed = self.shared.clock.speed().max(0.1);
        Some(Duration::from_secs_f64(((next - self.shared.clock.now()) / speed).max(0.0)))
    }

    pub fn poll_frame(&self) -> Option<VideoFrame> {
        let epoch = self.shared.generation();
        let state = self.shared.info.lock().state;
        let t = if self.shared.clock.is_running() || state == PlaybackState::Paused {
            self.shared.clock.now()
        } else {
            self.shared.frames.first_pts().unwrap_or(f64::NEG_INFINITY)
        };
        let (frame, dropped) = self.shared.frames.pop_due(epoch, t);
        if dropped > 0 {
            self.shared.stats.lock().dropped_frames += dropped as u64;
        }
        frame
    }

    pub fn status(&self) -> Status {
        let info = self.shared.info.lock();
        let stats = self.shared.stats.lock();
        let position = self.shared.clock.now();
        let is_live = self.session.lock().as_ref().map(|s| s.source.is_live()).unwrap_or(false);
        let latency = if is_live {
            info.pdt_anchor.map(|anchor| latency_at(anchor, position))
        } else {
            None
        };
        Status {
            state: info.state,
            error: info.error.clone(),
            is_live,
            position,
            duration: info.duration,
            buffered: (info.buffered_until - position).max(0.0),
            qualities: info.qualities.clone(),
            quality: info.quality.clone(),
            ads: info.ads.clone(),
            latency,
            video_size: stats.video_size,
            dropped_frames: stats.dropped_frames,
            decoded_frames: stats.decoded_frames,
            decoder: stats.decoder,
            volume: f32::from_bits(self.shared.volume.load(Ordering::SeqCst)),
            muted: self.shared.muted.load(Ordering::SeqCst),
            muted_segments: info.muted_segments.clone(),
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if let Some(s) = self.session.lock().take() {
            s.cancel.store(true, Ordering::SeqCst);
        }
        self.shared.stopped.store(true, Ordering::SeqCst);
        self.shared.generation.fetch_add(1, Ordering::SeqCst);
        self.shared.frames.clear();
        self.shared.audio.clear();
        self.wake();
    }
}

fn latency_at(anchor: f64, position: f64) -> f64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    (now - (anchor + position)).max(0.0)
}

fn try_spawn(name: &str, f: impl FnOnce() + Send + 'static) -> Option<JoinHandle<()>> {
    match std::thread::Builder::new().name(name.to_string()).spawn(f) {
        Ok(h) => Some(h),
        Err(e) => {
            log::error!("failed to spawn {name}: {e}");
            None
        }
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn(f)
        .expect("spawn thread")
}

fn run_controller(shared: Arc<Shared>) {
    let mut output = audio::open_output(&shared);
    let mut output_running: Option<bool> = None;
    let mut last_gen = u64::MAX;
    let mut underrun_since: Option<Instant> = None;
    let mut behind_since: Option<Instant> = None;
    let mut active = false;
    while !shared.stopped() {
        std::thread::park_timeout(Duration::from_millis(if active { 10 } else { 250 }));
        let epoch = shared.generation();
        if epoch != last_gen {
            last_gen = epoch;
            underrun_since = None;
        }
        let state = shared.info.lock().state;
        active = matches!(state, PlaybackState::Loading | PlaybackState::Buffering | PlaybackState::Playing);
        if output_running != Some(active) {
            if let Some(stream) = &output {
                output_running = Some(active);
                if active {
                    if let Err(e) = stream.play() {
                        log::error!("failed to start audio output: {e}");
                        shared.audio_unavailable.store(true, Ordering::SeqCst);
                        output = None;
                    }
                } else if let Err(e) = stream.pause() {
                    log::warn!("failed to pause audio output: {e}");
                }
            }
        }
        let flags = &shared.session_flags;
        let saw_video = flags.saw_video.load(Ordering::SeqCst);
        let saw_audio = flags.saw_audio.load(Ordering::SeqCst);
        let ended = flags.source_ended.load(Ordering::SeqCst);
        let audio_out = saw_audio && !shared.audio_unavailable.load(Ordering::SeqCst);
        let audio_buffered = shared.audio.buffered(epoch);
        let frames = shared.frames.len();

        match state {
            PlaybackState::Loading | PlaybackState::Buffering => {
                let waited = shared.info.lock().waiting_since.elapsed();
                let threshold = if state == PlaybackState::Loading { 0.6 } else { 1.0 };
                let audio_ready = !audio_out || audio_buffered >= threshold;
                let video_ready = !saw_video || frames > 0;
                let anything = saw_audio || saw_video;
                let timeout = waited > Duration::from_secs(4) && (frames > 0 || audio_buffered > 0.0);
                let ready = anything
                    && ((audio_ready && video_ready)
                        || timeout
                        || (ended && (frames > 0 || (audio_buffered > 0.0 && !saw_video))));
                if !ready {
                    if ended && frames == 0 && audio_buffered <= 0.0 && anything {
                        shared.info.lock().state = PlaybackState::Ended;
                    }
                    continue;
                }
                shared.frames.touch();
                shared.clock.set_audio_driven(audio_out);
                if state == PlaybackState::Loading {
                    let video_start = shared.frames.first_pts();
                    let audio_start = shared.audio.first_pts(epoch);
                    let min_pts = shared.min_pts();
                    let start = match (video_start, audio_start) {
                        (Some(v), _) => v,
                        (None, Some(a)) => a,
                        (None, None) => 0.0,
                    }
                    .max(if min_pts.is_finite() { min_pts } else { f64::NEG_INFINITY });
                    shared.audio.discard_before(epoch, start);
                    shared.clock.start_at(start);
                } else {
                    shared.clock.start();
                }
                let mut info = shared.info.lock();
                if shared.generation() == epoch && matches!(info.state, PlaybackState::Loading | PlaybackState::Buffering) {
                    info.state = PlaybackState::Playing;
                }
                underrun_since = None;
            }
            PlaybackState::Playing => {
                if shared.catch_up.load(Ordering::Relaxed) {
                    let (ahead, ad) = {
                        let info = shared.info.lock();
                        (info.buffered_until - shared.clock.now(), info.ads.showing_ad)
                    };
                    if ahead > LIVE_CATCH_UP_THRESHOLD && !ad {
                        let since = *behind_since.get_or_insert_with(Instant::now);
                        if since.elapsed() > Duration::from_millis(1500) {
                            shared.skip_to_live_edge(LIVE_EDGE_BUFFER);
                            behind_since = None;
                        }
                    } else {
                        behind_since = None;
                    }
                }
                let starving = if audio_out { audio_buffered <= 0.0 } else { frames == 0 };
                if starving {
                    if ended && frames == 0 {
                        shared.clock.pause();
                        shared.info.lock().state = PlaybackState::Ended;
                        continue;
                    }
                    let since = *underrun_since.get_or_insert_with(Instant::now);
                    if since.elapsed() > Duration::from_millis(if audio_out { 150 } else { 500 }) {
                        shared.clock.pause();
                        let mut info = shared.info.lock();
                        if info.state == PlaybackState::Playing {
                            info.state = PlaybackState::Buffering;
                            info.waiting_since = Instant::now();
                        }
                        underrun_since = None;
                    }
                } else {
                    underrun_since = None;
                }
            }
            _ => {}
        }
    }
}
