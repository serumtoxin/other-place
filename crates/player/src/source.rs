use std::collections::{HashSet, VecDeque};
use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use crossbeam_channel::{SendTimeoutError, Sender};

use crate::access::{self, ClipQuality};
use crate::adblock::AdBlocker;
use crate::hls::{self, MediaPlaylist, Variant};
use crate::fmp4;
use crate::ts::{self, EsKind, TsDemuxer};
use crate::{Packet, Shared};

pub struct SourceCtx {
    pub shared: Arc<Shared>,
    pub epoch: u64,
    pub cancel: Arc<AtomicBool>,
    pub video_tx: Sender<Packet>,
    pub audio_tx: Sender<Packet>,
    pub client: reqwest::blocking::Client,
    pub device_id: String,
    pub auth: Vec<access::PlaybackAuth>,
}

impl SourceCtx {
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
            || self.shared.stopped()
            || self.shared.generation() != self.epoch
    }

    fn send(&self, pkt: Packet, video: bool) -> bool {
        let tx = if video { &self.video_tx } else { &self.audio_tx };
        if video && pkt.key {
            self.shared.note_keyframe(pkt.pts);
        }
        let mut pkt = pkt;
        loop {
            if self.cancelled() {
                return false;
            }
            match tx.send_timeout(pkt, Duration::from_millis(100)) {
                Ok(()) => return true,
                Err(SendTimeoutError::Timeout(p)) => pkt = p,
                Err(SendTimeoutError::Disconnected(_)) => return false,
            }
        }
    }

    fn get_text(&self, url: &str) -> Result<String> {
        let resp = self.client.get(url).send()?;
        let status = resp.status();
        if !status.is_success() {
            bail!("HTTP {status}");
        }
        Ok(resp.text()?)
    }

    fn get_bytes(&self, url: &str) -> Result<Vec<u8>> {
        use std::io::Read;
        let mut last_err = anyhow!("no attempts");
        let mut chunk = vec![0u8; 64 * 1024];
        for attempt in 0..3 {
            if self.cancelled() {
                bail!("cancelled");
            }
            match self.client.get(url).send().and_then(|r| r.error_for_status()) {
                Ok(mut r) => {
                    let mut data = Vec::with_capacity(r.content_length().unwrap_or(0) as usize);
                    loop {
                        if self.cancelled() {
                            bail!("cancelled");
                        }
                        match r.read(&mut chunk) {
                            Ok(0) => return Ok(data),
                            Ok(n) => data.extend_from_slice(&chunk[..n]),
                            Err(e) => {
                                last_err = e.into();
                                break;
                            }
                        }
                    }
                }
                Err(e) => last_err = e.into(),
            }
            std::thread::sleep(Duration::from_millis(200 * (attempt + 1)));
        }
        Err(last_err)
    }
}

pub(crate) struct SeekGop {
    target: f64,
    holding: bool,
    held: Vec<Packet>,
}

impl SeekGop {
    const SLACK: f64 = 0.001;

    pub(crate) fn new(target: f64) -> Self {
        Self { target, holding: target > 0.0, held: Vec::new() }
    }

    fn holding(&self) -> bool {
        self.holding
    }

    fn skippable(target: f64, pkt: &Packet) -> bool {
        !pkt.key && pkt.pts < target - Self::SLACK && ts::h264_is_disposable(&pkt.data)
    }

    pub(crate) fn offer(&mut self, pkt: Packet) -> Option<Vec<Packet>> {
        if !self.holding {
            return Some(vec![pkt]);
        }
        if pkt.pts > self.target + Self::SLACK {
            self.holding = false;
            let mut out = std::mem::take(&mut self.held);
            out.push(pkt);
            return Some(out);
        }
        if pkt.key {
            self.held.clear();
        } else if Self::skippable(self.target, &pkt) {
            return None;
        }
        self.held.push(pkt);
        None
    }

    pub(crate) fn release(&mut self) -> Vec<Packet> {
        self.holding = false;
        std::mem::take(&mut self.held)
    }
}

fn send_video(ctx: &SourceCtx, gop: Option<&mut SeekGop>, pkt: Packet) -> bool {
    match gop {
        Some(g) if g.holding() => match g.offer(pkt) {
            Some(ready) => ready.into_iter().all(|p| ctx.send(p, true)),
            None => true,
        },
        _ => ctx.send(pkt, true),
    }
}

struct Timeline {
    offset: Option<f64>,
    prev_end: Option<f64>,
}

impl Timeline {
    fn new() -> Self {
        Self { offset: None, prev_end: None }
    }

    fn begin_segment(&mut self, first_raw: f64, hint_start: Option<f64>, discontinuity: bool) {
        match (self.offset, self.prev_end) {
            (None, _) => self.offset = Some(hint_start.unwrap_or(0.0) - first_raw),
            (Some(off), Some(end)) => {
                let candidate = first_raw + off;
                if discontinuity || (candidate - end).abs() > 1.0 {
                    self.offset = Some(end - first_raw);
                }
            }
            _ => {}
        }
    }

    fn map(&self, raw: f64) -> f64 {
        raw + self.offset.unwrap_or(0.0)
    }

    fn end_segment(&mut self, end: f64) {
        self.prev_end = Some(end);
    }
}

fn push_ts_segment(
    ctx: &SourceCtx,
    demuxer: &mut TsDemuxer,
    timeline: &mut Timeline,
    data: &[u8],
    hint_start: Option<f64>,
    discontinuity: bool,
    min_pts: f64,
    gop: &mut SeekGop,
) -> Option<f64> {
    let pes = demuxer.demux(data);
    let first_raw = pes
        .iter()
        .filter_map(|p| p.pts)
        .min()
        .map(|p| p as f64 / 90_000.0)?;
    timeline.begin_segment(first_raw, hint_start, discontinuity);
    let seg_start = timeline.map(first_raw);
    let mut seg_end = seg_start;
    let mut last_video_pts: Option<f64> = None;
    let mut audio_config: Option<Arc<[u8]>> = None;

    let mut frame_duration = 1.0 / 60.0;
    for (raw, data) in ts::video_access_units(&pes) {
        let pts = match raw {
            Some(raw) => timeline.map(raw as f64 / 90_000.0),
            None => match last_video_pts {
                Some(prev) => prev + frame_duration,
                None => continue,
            },
        };
        let key = ts::h264_is_keyframe(&data);
        if let Some(prev) = last_video_pts {
            let d = (pts - prev).abs();
            if d > 0.001 && d < 0.2 {
                frame_duration = frame_duration.min(d);
                seg_end = seg_end.max(pts + d);
            }
        }
        last_video_pts = Some(pts);
        seg_end = seg_end.max(pts);
        ctx.shared.session_flags.saw_video.store(true, Ordering::Relaxed);
        if !send_video(ctx, Some(&mut *gop), Packet { epoch: ctx.epoch, pts, data, key, audio_config: None }) {
            return None;
        }
    }
    for p in pes.into_iter().filter(|p| p.kind == EsKind::Audio) {
        let Some(raw) = p.pts else { continue };
        let pts = timeline.map(raw as f64 / 90_000.0);
        for (i, (cfg, frame)) in ts::split_adts(&p.data).into_iter().enumerate() {
            let rate = cfg.sample_rate() as f64;
            let fpts = pts + i as f64 * 1024.0 / rate;
            seg_end = seg_end.max(fpts + 1024.0 / rate);
            if fpts < min_pts - 0.1 {
                continue;
            }
            let asc = cfg.audio_specific_config();
            let config = match &audio_config {
                Some(c) if c.as_ref() == asc.as_slice() => c.clone(),
                _ => {
                    let c: Arc<[u8]> = asc.into();
                    audio_config = Some(c.clone());
                    c
                }
            };
            ctx.shared.session_flags.saw_audio.store(true, Ordering::Relaxed);
            if !ctx.send(
                Packet {
                    epoch: ctx.epoch,
                    pts: fpts,
                    data: frame.to_vec(),
                    key: true,
                    audio_config: Some(config),
                },
                false,
            ) {
                return None;
            }
        }
    }
    timeline.end_segment(seg_end);
    ctx.shared.set_buffered_until(seg_end);
    Some(seg_start)
}

struct SegmentSink<'a> {
    ctx: &'a SourceCtx,
    seg_start: Option<f64>,
    seg_end: f64,
    last_video_pts: Option<f64>,
    frame_duration: f64,
    audio_config: Option<Arc<[u8]>>,
    discontinuity: bool,
    hint: Option<f64>,
    min_pts: f64,
    gop: Option<&'a mut SeekGop>,
}

impl<'a> SegmentSink<'a> {
    fn new(ctx: &'a SourceCtx, discontinuity: bool) -> Self {
        Self {
            ctx,
            seg_start: None,
            seg_end: 0.0,
            last_video_pts: None,
            frame_duration: 1.0 / 60.0,
            audio_config: None,
            discontinuity,
            hint: None,
            min_pts: f64::NEG_INFINITY,
            gop: None,
        }
    }

    fn finish(&self, timeline: &mut Timeline) {
        if self.seg_start.is_some() {
            timeline.end_segment(self.seg_end);
            self.ctx.shared.set_buffered_until(self.seg_end);
        }
    }

    fn audio_frame(&mut self, timeline: &mut Timeline, raw: u64, duration: f64, data: Vec<u8>, asc: &Arc<[u8]>) -> bool {
        self.begin(timeline, raw);
        let pts = timeline.map(raw as f64 / 90_000.0);
        self.seg_end = self.seg_end.max(pts + duration);
        if pts < self.min_pts - 0.1 {
            return true;
        }
        self.ctx.shared.session_flags.saw_audio.store(true, Ordering::Relaxed);
        self.ctx.send(
            Packet { epoch: self.ctx.epoch, pts, data, key: true, audio_config: Some(asc.clone()) },
            false,
        )
    }

    fn begin(&mut self, timeline: &mut Timeline, raw: u64) {
        if self.seg_start.is_none() {
            let first = raw as f64 / 90_000.0;
            timeline.begin_segment(first, self.hint, self.discontinuity);
            let start = timeline.map(first);
            self.seg_start = Some(start);
            self.seg_end = start;
        }
    }

    fn video(&mut self, timeline: &mut Timeline, raw: Option<u64>, data: Vec<u8>) -> bool {
        if let Some(r) = raw {
            self.begin(timeline, r);
        }
        if self.seg_start.is_none() {
            return true;
        }
        let pts = match raw {
            Some(r) => timeline.map(r as f64 / 90_000.0),
            None => match self.last_video_pts {
                Some(prev) => prev + self.frame_duration,
                None => return true,
            },
        };
        let key = ts::h264_is_keyframe(&data);
        if let Some(prev) = self.last_video_pts {
            let d = (pts - prev).abs();
            if d > 0.001 && d < 0.2 {
                self.frame_duration = self.frame_duration.min(d);
                self.seg_end = self.seg_end.max(pts + d);
            }
        }
        self.last_video_pts = Some(pts);
        self.seg_end = self.seg_end.max(pts);
        self.ctx.shared.session_flags.saw_video.store(true, Ordering::Relaxed);
        self.ctx.shared.set_buffered_until(pts);
        send_video(self.ctx, self.gop.as_deref_mut(), Packet { epoch: self.ctx.epoch, pts, data, key, audio_config: None })
    }

    fn audio(&mut self, timeline: &mut Timeline, pes: ts::Pes) -> bool {
        let Some(raw) = pes.pts else { return true };
        self.begin(timeline, raw);
        let pts = timeline.map(raw as f64 / 90_000.0);
        for (i, (cfg, frame)) in ts::split_adts(&pes.data).into_iter().enumerate() {
            let rate = cfg.sample_rate() as f64;
            let fpts = pts + i as f64 * 1024.0 / rate;
            self.seg_end = self.seg_end.max(fpts + 1024.0 / rate);
            let asc = cfg.audio_specific_config();
            let config = match &self.audio_config {
                Some(c) if c.as_ref() == asc.as_slice() => c.clone(),
                _ => {
                    let c: Arc<[u8]> = asc.into();
                    self.audio_config = Some(c.clone());
                    c
                }
            };
            self.ctx.shared.session_flags.saw_audio.store(true, Ordering::Relaxed);
            if !self.ctx.send(
                Packet { epoch: self.ctx.epoch, pts: fpts, data: frame.to_vec(), key: true, audio_config: Some(config) },
                false,
            ) {
                return false;
            }
        }
        true
    }
}

fn stream_ts_segment(
    ctx: &SourceCtx,
    demuxer: &mut TsDemuxer,
    timeline: &mut Timeline,
    url: &str,
    discontinuity: bool,
) -> Result<Option<f64>> {
    use std::io::Read;
    let mut resp = ctx.client.get(url).send()?.error_for_status()?;
    let mut sink = SegmentSink::new(ctx, discontinuity);
    let mut splitter = ts::AuSplitter::default();
    let mut carry = Vec::new();
    let mut chunk = vec![0u8; 188 * 64];
    let mut pes = Vec::new();
    let mut aus = Vec::new();
    loop {
        if ctx.cancelled() {
            return Ok(sink.seg_start);
        }
        let n = resp.read(&mut chunk)?;
        if n == 0 {
            demuxer.flush(&mut pes);
        } else {
            demuxer.feed(&mut carry, &chunk[..n], &mut pes);
        }
        for p in pes.drain(..) {
            match p.kind {
                EsKind::Video => splitter.feed(p, &mut aus),
                EsKind::Audio => {
                    if !sink.audio(timeline, p) {
                        return Ok(sink.seg_start);
                    }
                }
            }
        }
        if n == 0 {
            splitter.finish(&mut aus);
        }
        for (raw, data) in aus.drain(..) {
            if !sink.video(timeline, raw, data) {
                return Ok(sink.seg_start);
            }
        }
        if n == 0 {
            break;
        }
    }
    if sink.seg_start.is_some() {
        timeline.end_segment(sink.seg_end);
        ctx.shared.set_buffered_until(sink.seg_end);
    }
    Ok(sink.seg_start)
}

#[derive(Default)]
struct InitCache {
    last: Option<(String, Arc<fmp4::Init>)>,
}

impl InitCache {
    fn get(&mut self, ctx: &SourceCtx, url: Option<&str>) -> Result<Arc<fmp4::Init>> {
        match (url, &self.last) {
            (Some(u), Some((l, init))) if u == l => Ok(init.clone()),
            (None, Some((_, init))) => Ok(init.clone()),
            (None, None) => bail!("fMP4 segment without an init section"),
            (Some(u), _) => {
                let init = Arc::new(fmp4::parse_init(&ctx.get_bytes(u)?)?);
                if let Some(v) = init.video() {
                    log::info!("fMP4 stream, video codec: {}", match v.codec {
                        fmp4::Codec::Hevc { .. } => "HEVC",
                        _ => "H.264",
                    });
                    if matches!(v.codec, fmp4::Codec::Hevc { .. }) {
                        bail!("HEVC streams are not supported yet");
                    }
                }
                self.last = Some((u.to_string(), init.clone()));
                Ok(init)
            }
        }
    }
}

fn push_fmp4(sink: &mut SegmentSink, init: &fmp4::Init, reader: &mut fmp4::FragmentReader, timeline: &mut Timeline, data: &[u8]) -> bool {
    let mut samples = Vec::new();
    reader.feed(init, data, &mut samples);
    for s in samples {
        let Some(track) = init.track(s.track) else { continue };
        let scale = track.timescale.max(1) as f64;
        let raw = (s.pts.max(0) as f64 / scale * 90_000.0) as u64;
        let ok = match &track.codec {
            fmp4::Codec::H264 { nal_len, params } | fmp4::Codec::Hevc { nal_len, params } => {
                let data = fmp4::to_annexb(&s.data, *nal_len, params, s.key);
                sink.video(timeline, Some(raw), data)
            }
            fmp4::Codec::Aac { asc } => {
                let rate = ts::AdtsConfig::from_asc(asc).map_or(48_000.0, |c| c.sample_rate() as f64);
                sink.audio_frame(timeline, raw, 1024.0 / rate, s.data, asc)
            }
            fmp4::Codec::Other => true,
        };
        if !ok {
            return false;
        }
    }
    true
}

fn stream_fmp4_segment(
    ctx: &SourceCtx,
    init: &fmp4::Init,
    timeline: &mut Timeline,
    url: &str,
    discontinuity: bool,
) -> Result<Option<f64>> {
    use std::io::Read;
    let mut resp = ctx.client.get(url).send()?.error_for_status()?;
    let mut sink = SegmentSink::new(ctx, discontinuity);
    let mut reader = fmp4::FragmentReader::default();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        if ctx.cancelled() {
            return Ok(sink.seg_start);
        }
        let n = resp.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        if !push_fmp4(&mut sink, init, &mut reader, timeline, &chunk[..n]) {
            return Ok(sink.seg_start);
        }
    }
    sink.finish(timeline);
    Ok(sink.seg_start)
}

pub fn choose_variant<'a>(variants: &'a [Variant], preferred: Option<&str>) -> Option<&'a Variant> {
    if let Some(pref) = preferred {
        if let Some(v) = variants.iter().find(|v| v.name == pref) {
            return Some(v);
        }
        let base = pref.split_whitespace().next().unwrap_or(pref);
        if let Some(v) = variants
            .iter()
            .find(|v| v.name.split_whitespace().next() == Some(base))
        {
            return Some(v);
        }
    }
    variants
        .iter()
        .filter(|v| !v.is_audio_only())
        .max_by_key(|v| v.bandwidth)
        .or_else(|| variants.first())
}

pub struct LiveOptions {
    pub channel: String,
    pub quality: Option<String>,
    pub adblock: bool,
    pub low_latency: bool,
}

pub fn run_live(ctx: &SourceCtx, opts: &LiveOptions) -> Result<()> {
    let channel = opts.channel.to_lowercase();
    let params = access::usher_params();
    let token = if opts.adblock {
        access::live_embed_access_token(&ctx.client, &channel, &ctx.auth)
            .or_else(|_| access::live_access_token(&ctx.client, &ctx.device_id, &channel, "popout", &ctx.auth))?
    } else {
        access::live_access_token(&ctx.client, &ctx.device_id, &channel, "site", &ctx.auth)?
    };
    let master_url = access::live_master_url(&channel, &params, &token);
    let master = ctx
        .get_text(&master_url)
        .map_err(|_| anyhow!("{channel} is offline"))?;
    let variants = hls::parse_master(&master, &master_url);
    log::info!(
        "offered qualities: {}",
        variants.iter().map(|v| format!("{} [{}]", v.name, v.codecs)).collect::<Vec<_>>().join(", ")
    );
    if let Some(info) = master.lines().find(|l| l.starts_with("#EXT-X-TWITCH-INFO:")) {
        let wanted: Vec<&str> = info
            .trim_start_matches("#EXT-X-TWITCH-INFO:")
            .split(',')
            .filter(|kv| kv.starts_with("TRANSCODESTACK=") || kv.starts_with("TRANSCODEMODE="))
            .collect();
        log::info!("stream transcode: {}", wanted.join(", "));
    }
    if variants.is_empty() {
        bail!("no playable variants (is the stream H.264?)");
    }
    let variant = choose_variant(&variants, opts.quality.as_deref())
        .context("no variant")?
        .clone();
    ctx.shared.set_qualities(&variants, &variant.name);

    let mut adblocker = AdBlocker::new(opts.adblock, &channel, params, ctx.device_id.clone(), ctx.auth.clone());
    adblocker.set_target_variant(&variant);

    let mut demuxer = TsDemuxer::new();
    let mut inits = InitCache::default();
    let mut timeline = Timeline::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut seen_order: VecDeque<String> = VecDeque::new();
    let mut last_pdt: Option<f64> = None;
    let mut first = true;
    let mut failures = 0;

    while !ctx.cancelled() {
        let started = Instant::now();
        let text = match ctx.get_text(&variant.url) {
            Ok(t) => {
                failures = 0;
                t
            }
            Err(e) => {
                failures += 1;
                if failures > 5 {
                    bail!("stream ended ({e})");
                }
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
        };
        let was_serving_main = adblocker.serving_main_live();
        let was_all_ad_laden = adblocker.status.all_backups_ad_laden;
        let was_archive = adblocker.status.using_archive;
        let text = adblocker.process(&ctx.client, text);
        ctx.shared.set_ad_status(adblocker.status.clone());
        let is_archive = adblocker.status.using_archive;
        if (!was_serving_main && adblocker.serving_main_live())
            || (was_all_ad_laden && !adblocker.status.all_backups_ad_laden)
            || (was_archive != is_archive)
        {
            log::info!("rejoining the live edge");
            first = true;
        }
        let playlist = hls::parse_media(&text, &variant.url);
        let mut segments: Vec<&hls::Segment> = playlist
            .segments
            .iter()
            .filter(|s| (opts.low_latency || !s.prefetch) && !(opts.adblock && s.fmp4 && !s.is_live_content()))
            .collect();
        if first && !segments.is_empty() {
            let complete: Vec<usize> = segments
                .iter()
                .enumerate()
                .filter(|(_, s)| !s.prefetch)
                .map(|(i, _)| i)
                .collect();
            let has_prefetch = segments.iter().any(|s| s.prefetch);
            let back = if has_prefetch || is_archive { 1 } else { 2 };
            let start = complete
                .len()
                .checked_sub(back)
                .and_then(|i| complete.get(i).copied())
                .unwrap_or(0);
            for skipped in segments.drain(..start) {
                if seen.insert(skipped.url.clone()) {
                    seen_order.push_back(skipped.url.clone());
                }
            }
            while seen_order.len() > 256 {
                if let Some(old) = seen_order.pop_front() {
                    seen.remove(&old);
                }
            }
            first = false;
        }

        let mut fetched_any = false;
        let mut fetched_prefetch = false;
        for seg in segments {
            if ctx.cancelled() {
                return Ok(());
            }
            if seen.contains(&seg.url) {
                if let Some(pdt) = seg.program_date_time.filter(|_| !seg.prefetch) {
                    last_pdt = Some(last_pdt.map_or(pdt, |l: f64| l.max(pdt)));
                }
                continue;
            }
            if let (Some(pdt), Some(last)) = (seg.program_date_time, last_pdt) {
                if pdt <= last + (seg.duration * 0.5).max(0.25) {
                    continue;
                }
            }
            seen.insert(seg.url.clone());
            seen_order.push_back(seg.url.clone());
            while seen_order.len() > 256 {
                if let Some(old) = seen_order.pop_front() {
                    seen.remove(&old);
                }
            }
            let result = if seg.fmp4 {
                match inits.get(ctx, seg.map.as_deref()) {
                    Ok(init) => stream_fmp4_segment(ctx, &init, &mut timeline, &seg.url, seg.discontinuity),
                    Err(e) => Err(e),
                }
            } else {
                stream_ts_segment(ctx, &mut demuxer, &mut timeline, &seg.url, seg.discontinuity)
            };
            let started = match result {
                Ok(s) => s,
                Err(e) => {
                    log::warn!("segment download failed: {e}");
                    continue;
                }
            };
            if let Some(start) = started {
                if let Some(pdt) = seg.program_date_time {
                    if !seg.prefetch {
                        ctx.shared.set_pdt_anchor(pdt - start);
                    }
                    last_pdt = Some(last_pdt.map_or(pdt, |l: f64| l.max(pdt)));
                }
            }
            fetched_any = true;
            fetched_prefetch |= seg.prefetch;
        }

        if playlist.end_list && !fetched_any {
            return Ok(());
        }
        if !fetched_prefetch {
            let interval = (playlist.target_duration / 2.0).clamp(0.5, 2.0);
            let elapsed = started.elapsed().as_secs_f64();
            if elapsed < interval {
                sleep_cancellable(ctx, Duration::from_secs_f64(interval - elapsed));
            }
        }
    }
    Ok(())
}

pub struct VodOptions {
    pub vod_id: String,
    pub start: f64,
    pub quality: Option<String>,
}

pub(crate) struct VodCache {
    key: (String, Option<String>),
    variants: Vec<Variant>,
    variant: String,
    playlist: Arc<MediaPlaylist>,
    muted_segments: Arc<[(f64, f64)]>,
}

fn resolve_vod(ctx: &SourceCtx, opts: &VodOptions) -> Result<(Vec<Variant>, String, Arc<MediaPlaylist>, Arc<[(f64, f64)]>)> {
    let key = (opts.vod_id.clone(), opts.quality.clone());
    if let Some(c) = ctx.shared.vod_cache.lock().as_ref().filter(|c| c.key == key) {
        return Ok((c.variants.clone(), c.variant.clone(), c.playlist.clone(), c.muted_segments.clone()));
    }
    let token = access::vod_access_token(&ctx.client, &ctx.device_id, &opts.vod_id, &ctx.auth)?;
    let params = access::usher_params();
    let master_url = access::vod_master_url(&opts.vod_id, &params, &token);
    let master = ctx
        .get_text(&master_url)
        .context("failed to load VOD playlist (it may be subscriber-only)")?;
    let variants = hls::parse_master(&master, &master_url);
    let variant = choose_variant(&variants, opts.quality.as_deref())
        .context("no playable VOD variant")?
        .clone();
    let text = ctx.get_text(&variant.url)?;
    let playlist = Arc::new(hls::parse_media(&text, &variant.url));
    let muted_segments: Arc<[(f64, f64)]> = playlist.muted_ranges().into();
    *ctx.shared.vod_cache.lock() = Some(VodCache {
        key,
        variants: variants.clone(),
        variant: variant.name.clone(),
        playlist: playlist.clone(),
        muted_segments: muted_segments.clone(),
    });
    Ok((variants, variant.name, playlist, muted_segments))
}

pub fn run_vod(ctx: &SourceCtx, opts: &VodOptions) -> Result<()> {
    let (variants, variant_name, playlist, muted_segments) = resolve_vod(ctx, opts)?;
    if ctx.cancelled() {
        return Ok(());
    }
    ctx.shared.set_qualities(&variants, &variant_name);
    ctx.shared.set_duration(Some(playlist.total_duration()));
    ctx.shared.set_muted_segments(muted_segments);

    let start_index = playlist
        .segments
        .iter()
        .rposition(|s| s.start <= opts.start + 0.001)
        .unwrap_or(0);
    let mut demuxer = TsDemuxer::new();
    let mut inits = InitCache::default();
    let mut timeline = Timeline::new();
    let mut gop = SeekGop::new(opts.start);
    for seg in &playlist.segments[start_index..] {
        if ctx.cancelled() {
            return Ok(());
        }
        let data = match ctx.get_bytes(&seg.url) {
            Ok(d) => d,
            Err(e) => {
                log::warn!("VOD segment failed: {e}");
                continue;
            }
        };
        timeline.offset = None;
        if seg.fmp4 {
            let init = inits.get(ctx, seg.map.as_deref())?;
            let mut sink = SegmentSink::new(ctx, false);
            sink.hint = Some(seg.start);
            sink.min_pts = opts.start;
            sink.gop = Some(&mut gop);
            let mut reader = fmp4::FragmentReader::default();
            if !push_fmp4(&mut sink, &init, &mut reader, &mut timeline, &data) {
                return Ok(());
            }
            sink.finish(&mut timeline);
            continue;
        }
        push_ts_segment(
            ctx,
            &mut demuxer,
            &mut timeline,
            &data,
            Some(seg.start),
            false,
            opts.start,
            &mut gop,
        );
    }
    for pkt in gop.release() {
        if !ctx.send(pkt, true) {
            return Ok(());
        }
    }
    Ok(())
}

pub struct ClipOptions {
    pub slug: String,
    pub start: f64,
    pub quality: Option<String>,
}

pub fn run_clip(ctx: &SourceCtx, opts: &ClipOptions) -> Result<()> {
    let qualities: Vec<ClipQuality> = access::clip_qualities(&ctx.client, &ctx.device_id, &opts.slug)?;
    let chosen = opts
        .quality
        .as_ref()
        .and_then(|q| qualities.iter().find(|c| &c.name == q))
        .unwrap_or(&qualities[0])
        .clone();
    ctx.shared.set_quality_names(
        qualities.iter().map(|q| q.name.clone()).collect(),
        &chosen.name,
    );

    let bytes = ctx.shared.cached_download(&chosen.url, || ctx.get_bytes(&chosen.url))?;
    let size = bytes.len() as u64;
    let mut reader = mp4::Mp4Reader::read_header(Cursor::new(bytes.as_slice()), size)
        .context("invalid clip file")?;

    let mut video_track = None;
    let mut audio_track = None;
    for (id, track) in reader.tracks() {
        match track.track_type() {
            Ok(mp4::TrackType::Video) => video_track = Some(*id),
            Ok(mp4::TrackType::Audio) => audio_track = Some(*id),
            _ => {}
        }
    }

    struct Item {
        track: u32,
        sample: u32,
        time: f64,
    }
    let mut items: Vec<Item> = Vec::new();
    let mut header = Vec::new();
    let mut asc: Option<Arc<[u8]>> = None;
    let mut nal_len = 4usize;
    let mut duration: f64 = 0.0;

    if let Some(vt) = video_track {
        let track = &reader.tracks()[&vt];
        let timescale = track.timescale() as f64;
        duration = duration.max(track.duration().as_secs_f64());
        if let Some(avc1) = track.trak.mdia.minf.stbl.stsd.avc1.as_ref() {
            nal_len = (avc1.avcc.length_size_minus_one as usize & 3) + 1;
            for sps in &avc1.avcc.sequence_parameter_sets {
                header.extend_from_slice(&[0, 0, 0, 1]);
                header.extend_from_slice(&sps.bytes);
            }
            for pps in &avc1.avcc.picture_parameter_sets {
                header.extend_from_slice(&[0, 0, 0, 1]);
                header.extend_from_slice(&pps.bytes);
            }
        } else {
            bail!("clip video is not H.264");
        }
        let _ = timescale;
        for s in 1..=track.sample_count() {
            items.push(Item { track: vt, sample: s, time: 0.0 });
        }
    }
    if let Some(at) = audio_track {
        let track = &reader.tracks()[&at];
        duration = duration.max(track.duration().as_secs_f64());
        if let Some(esds) = track
            .trak
            .mdia
            .minf
            .stbl
            .stsd
            .mp4a
            .as_ref()
            .and_then(|m| m.esds.as_ref())
        {
            let ds = &esds.es_desc.dec_config.dec_specific;
            let cfg = ts::AdtsConfig {
                object_type: ds.profile,
                freq_index: ds.freq_index,
                channel_config: ds.chan_conf,
            };
            asc = Some(cfg.audio_specific_config().into());
        }
        for s in 1..=track.sample_count() {
            items.push(Item { track: at, sample: s, time: 0.0 });
        }
    }
    ctx.shared.set_duration(Some(duration));

    let mut packets: Vec<(f64, f64, bool, Packet)> = Vec::with_capacity(items.len());
    for item in &mut items {
        let timescale = reader.tracks()[&item.track].timescale() as f64;
        let Ok(Some(sample)) = reader.read_sample(item.track, item.sample) else { continue };
        let dts = sample.start_time as f64 / timescale;
        let pts = (sample.start_time as i64 + sample.rendering_offset as i64) as f64 / timescale;
        item.time = dts;
        if Some(item.track) == video_track {
            let mut data = Vec::with_capacity(sample.bytes.len() + header.len() + 16);
            if sample.is_sync {
                data.extend_from_slice(&header);
            }
            let b = &sample.bytes[..];
            let mut i = 0;
            while i + nal_len <= b.len() {
                let mut len = 0usize;
                for k in 0..nal_len {
                    len = (len << 8) | b[i + k] as usize;
                }
                i += nal_len;
                if i + len > b.len() {
                    break;
                }
                data.extend_from_slice(&[0, 0, 0, 1]);
                data.extend_from_slice(&b[i..i + len]);
                i += len;
            }
            packets.push((
                dts,
                pts,
                true,
                Packet { epoch: ctx.epoch, pts, data, key: sample.is_sync, audio_config: None },
            ));
        } else {
            packets.push((
                dts,
                pts,
                false,
                Packet {
                    epoch: ctx.epoch,
                    pts,
                    data: sample.bytes.to_vec(),
                    key: true,
                    audio_config: asc.clone(),
                },
            ));
        }
    }
    packets.sort_by(|a, b| a.0.total_cmp(&b.0));

    let start_dts = clip_start_dts(
        packets.iter().filter(|(.., is_video, _)| *is_video).map(|(dts, pts, _, p)| (*dts, *pts, p.key)),
        opts.start,
    );

    for (dts, pts, is_video, pkt) in packets {
        if ctx.cancelled() {
            return Ok(());
        }
        if is_video {
            if dts < start_dts || SeekGop::skippable(opts.start, &pkt) {
                continue;
            }
            ctx.shared.session_flags.saw_video.store(true, Ordering::Relaxed);
        } else {
            if pts < opts.start - 0.05 {
                continue;
            }
            ctx.shared.session_flags.saw_audio.store(true, Ordering::Relaxed);
        }
        ctx.shared.set_buffered_until(pts);
        if !ctx.send(pkt, is_video) {
            return Ok(());
        }
    }
    Ok(())
}

fn clip_start_dts(video: impl Iterator<Item = (f64, f64, bool)>, target: f64) -> f64 {
    video
        .filter(|(_, pts, key)| *key && *pts <= target + SeekGop::SLACK)
        .map(|(dts, ..)| dts)
        .fold(0.0f64, f64::max)
}

fn sleep_cancellable(ctx: &SourceCtx, d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end && !ctx.cancelled() {
        std::thread::sleep(Duration::from_millis(20).min(end - Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkt(pts: f64, key: bool) -> Packet {
        Packet { epoch: 1, pts, data: Vec::new(), key, audio_config: None }
    }

    fn run(gop: &mut SeekGop, input: &[(f64, bool)]) -> Vec<f64> {
        let mut out = Vec::new();
        for &(pts, key) in input {
            if let Some(ready) = gop.offer(pkt(pts, key)) {
                out.extend(ready.iter().map(|p| p.pts));
            }
        }
        out
    }

    #[test]
    fn pictures_nothing_refers_to_are_left_out_before_the_target() {
        let non_ref = vec![0, 0, 0, 1, 0x09, 0xF0, 0, 0, 1, 0x01, 0xAA];
        let reference = vec![0, 0, 0, 1, 0x09, 0xF0, 0, 0, 1, 0x41, 0xAA];
        let with = |pts: f64, key: bool, data: &Vec<u8>| Packet { epoch: 1, pts, data: data.clone(), key, audio_config: None };
        let mut gop = SeekGop::new(1.0);
        assert!(gop.offer(with(0.0, true, &reference)).is_none());
        assert!(gop.offer(with(0.2, false, &reference)).is_none());
        assert!(gop.offer(with(0.4, false, &non_ref)).is_none());
        assert!(gop.offer(with(0.6, false, &reference)).is_none());
        assert!(gop.offer(with(0.8, false, &non_ref)).is_none());
        assert!(gop.offer(with(1.0, false, &non_ref)).is_none());
        let out: Vec<f64> = gop.offer(with(1.2, false, &non_ref)).unwrap().iter().map(|p| p.pts).collect();
        assert_eq!(out, vec![0.0, 0.2, 0.6, 1.0, 1.2]);
    }

    fn stream() -> Vec<(f64, bool)> {
        (0..16).map(|i| (i as f64 * 0.5, i % 4 == 0)).collect()
    }

    #[test]
    fn starts_at_the_last_keyframe_before_the_target() {
        let mut gop = SeekGop::new(2.75);
        let out = run(&mut gop, &stream());
        assert_eq!(out.first(), Some(&2.0));
        assert_eq!(out.len(), 12);
        assert!(gop.release().is_empty());
    }

    #[test]
    fn target_on_a_keyframe_starts_there() {
        let mut gop = SeekGop::new(4.0);
        let out = run(&mut gop, &stream());
        assert_eq!(out.first(), Some(&4.0));
    }

    #[test]
    fn nothing_is_sent_until_the_target_is_passed() {
        let mut gop = SeekGop::new(2.75);
        let out = run(&mut gop, &stream()[..6]);
        assert!(out.is_empty());
        let out = run(&mut gop, &[(3.0, false)]);
        assert_eq!(out, vec![2.0, 2.5, 3.0]);
    }

    #[test]
    fn reordered_frames_keep_their_decode_order() {
        let input = [(0.0, true), (0.3, false), (0.1, false), (0.2, false), (0.4, false)];
        let mut gop = SeekGop::new(0.15);
        let out = run(&mut gop, &input);
        assert_eq!(out, vec![0.0, 0.3, 0.1, 0.2, 0.4]);
    }

    #[test]
    fn a_stream_that_ends_early_releases_the_last_gop() {
        let mut gop = SeekGop::new(100.0);
        assert!(run(&mut gop, &stream()).is_empty());
        let held = gop.release();
        assert_eq!(held.first().map(|p| p.pts), Some(6.0));
        assert_eq!(held.len(), 4);
        assert_eq!(run(&mut gop, &[(8.0, false)]), vec![8.0]);
    }

    #[test]
    fn no_target_means_no_holding() {
        let mut gop = SeekGop::new(0.0);
        assert_eq!(run(&mut gop, &[(0.0, true), (0.5, false)]), vec![0.0, 0.5]);
    }

    #[test]
    fn clip_seek_starts_at_the_keyframe_shown_before_the_target() {
        let video = [(0.0, 0.1, true), (0.5, 0.6, false), (2.0, 2.1, true), (2.5, 2.6, false)];
        assert_eq!(clip_start_dts(video.iter().copied(), 2.2), 2.0);
        assert_eq!(clip_start_dts(video.iter().copied(), 2.05), 0.0);
        assert_eq!(clip_start_dts(video.iter().copied(), 0.0), 0.0);
    }
}
