use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait};
use crossbeam_channel::Receiver;
use parking_lot::{Condvar, Mutex};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_AAC, CodecParameters, Decoder as _, DecoderOptions};
use symphonia::core::formats::Packet as SymPacket;
use symphonia::default::codecs::AacDecoder;

use crate::{Packet, Shared};

const AUDIO_BUFFER_SECS: f64 = 2.0;

struct Chunk {
    epoch: u64,
    pts: f64,
    samples: Vec<f32>,
    pos: usize,
    speed: f64,
}

pub struct AudioQueue {
    chunks: Mutex<VecDeque<Chunk>>,
    space: Condvar,
    format: Mutex<Option<(u32, u16)>>,
}

impl AudioQueue {
    pub fn new() -> Self {
        Self {
            chunks: Mutex::new(VecDeque::new()),
            space: Condvar::new(),
            format: Mutex::new(None),
        }
    }

    pub fn clear(&self) {
        self.chunks.lock().clear();
        self.space.notify_all();
    }

    pub fn format(&self) -> Option<(u32, u16)> {
        *self.format.lock()
    }

    pub fn buffered(&self, epoch: u64) -> f64 {
        let Some((rate, channels)) = self.format() else { return 0.0 };
        let q = self.chunks.lock();
        let frames: f64 = q
            .iter()
            .filter(|c| c.epoch == epoch)
            .map(|c| (c.samples.len() / channels as usize - c.pos) as f64 * c.speed)
            .sum();
        frames / rate as f64
    }

    pub fn first_pts(&self, epoch: u64) -> Option<f64> {
        let (rate, _) = self.format()?;
        let q = self.chunks.lock();
        q.iter()
            .find(|c| c.epoch == epoch)
            .map(|c| c.pts + c.pos as f64 * c.speed / rate as f64)
    }

    pub fn discard_before(&self, epoch: u64, t: f64) {
        let Some((rate, channels)) = self.format() else { return };
        let mut q = self.chunks.lock();
        while let Some(c) = q.front_mut() {
            if c.epoch != epoch {
                q.pop_front();
                continue;
            }
            let frames = c.samples.len() / channels as usize;
            let start = c.pts + c.pos as f64 * c.speed / rate as f64;
            let end = c.pts + frames as f64 * c.speed / rate as f64;
            if end <= t {
                q.pop_front();
            } else {
                if start < t {
                    let skip = ((t - c.pts) / c.speed * rate as f64) as usize;
                    c.pos = skip.min(frames);
                }
                break;
            }
        }
        self.space.notify_all();
    }

    fn push(&self, shared: &Shared, chunk: Chunk) -> bool {
        let Some((rate, channels)) = self.format() else { return false };
        let max_frames = (AUDIO_BUFFER_SECS * rate as f64) as usize;
        let mut q = self.chunks.lock();
        loop {
            if shared.generation() != chunk.epoch || shared.stopped() {
                return false;
            }
            let frames: usize = q
                .iter()
                .map(|c| c.samples.len() / channels as usize - c.pos)
                .sum();
            if frames < max_frames {
                break;
            }
            self.space.wait(&mut q);
        }
        q.push_back(chunk);
        true
    }
}

pub fn open_output(shared: &Arc<Shared>) -> Option<cpal::Stream> {
    let host = cpal::default_host();
    let Some(device) = host.default_output_device() else {
        log::warn!("no audio output device; falling back to wall clock");
        shared.audio_unavailable.store(true, Ordering::SeqCst);
        return None;
    };
    let supported = match device.default_output_config() {
        Ok(c) => c,
        Err(e) => {
            log::warn!("no default output config: {e}");
            shared.audio_unavailable.store(true, Ordering::SeqCst);
            return None;
        }
    };
    let config: cpal::StreamConfig = supported.config();
    let rate = config.sample_rate.0;
    let channels = config.channels;
    *shared.audio.format.lock() = Some((rate, channels));

    let cb_shared = shared.clone();
    let err_fn = |e| log::error!("audio stream error: {e}");
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => device.build_output_stream(
            &config,
            move |out: &mut [f32], info: &cpal::OutputCallbackInfo| {
                fill(&cb_shared, out, rate, channels, info);
            },
            err_fn,
            None,
        ),
        cpal::SampleFormat::I16 => {
            let mut scratch = Vec::new();
            device.build_output_stream(
                &config,
                move |out: &mut [i16], info: &cpal::OutputCallbackInfo| {
                    scratch.resize(out.len(), 0.0f32);
                    fill(&cb_shared, &mut scratch, rate, channels, info);
                    for (o, s) in out.iter_mut().zip(scratch.iter()) {
                        *o = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                    }
                },
                err_fn,
                None,
            )
        }
        other => {
            log::warn!("unsupported sample format {other:?}, trying f32");
            device.build_output_stream(
                &config,
                move |out: &mut [f32], info: &cpal::OutputCallbackInfo| {
                    fill(&cb_shared, out, rate, channels, info);
                },
                err_fn,
                None,
            )
        }
    };
    match stream {
        Ok(s) => Some(s),
        Err(e) => {
            log::error!("failed to open audio output: {e}");
            shared.audio_unavailable.store(true, Ordering::SeqCst);
            None
        }
    }
}

fn fill(shared: &Shared, out: &mut [f32], rate: u32, channels: u16, info: &cpal::OutputCallbackInfo) {
    out.fill(0.0);
    if !shared.clock.is_running() {
        return;
    }
    let epoch = shared.generation();
    let volume = if shared.muted.load(Ordering::Relaxed) {
        0.0
    } else {
        f32::from_bits(shared.volume.load(Ordering::Relaxed))
    };
    let volume = volume * volume;
    let ch = channels as usize;
    let total_frames = out.len() / ch;
    let mut written = 0usize;
    let mut first_pts = None;
    {
        let mut q = shared.audio.chunks.lock();
        while written < total_frames {
            let Some(c) = q.front_mut() else { break };
            if c.epoch != epoch {
                q.pop_front();
                continue;
            }
            let frames = c.samples.len() / ch;
            if c.pos >= frames {
                q.pop_front();
                continue;
            }
            if first_pts.is_none() {
                first_pts = Some((c.pts + c.pos as f64 * c.speed / rate as f64, c.speed));
            }
            let n = (frames - c.pos).min(total_frames - written);
            let src = &c.samples[c.pos * ch..(c.pos + n) * ch];
            let dst = &mut out[written * ch..(written + n) * ch];
            for (d, s) in dst.iter_mut().zip(src) {
                *d = s * volume;
            }
            c.pos += n;
            written += n;
        }
    }
    shared.audio.space.notify_all();
    if let Some((pts, speed)) = first_pts {
        let ts = info.timestamp();
        let latency = ts
            .playback
            .duration_since(&ts.callback)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        shared.clock.update_audio(pts - latency * speed);
    }
    if written < total_frames {
        shared.stats.lock().audio_underruns += 1;
    }
}

struct Converter {
    in_rate: u32,
    out_rate: u32,
    in_channels: usize,
    out_channels: usize,
    phase: f64,
    last: Vec<f32>,
}

impl Converter {
    fn new(in_rate: u32, in_channels: usize, out_rate: u32, out_channels: usize) -> Self {
        Self {
            in_rate,
            out_rate,
            in_channels,
            out_channels,
            phase: 0.0,
            last: vec![0.0; in_channels],
        }
    }

    fn map_channels(&self, frame: &[f32], out: &mut Vec<f32>) {
        match (self.in_channels, self.out_channels) {
            (a, b) if a == b => out.extend_from_slice(frame),
            (1, b) => out.extend(std::iter::repeat_n(frame[0], b)),
            (_, 1) => out.push(frame.iter().sum::<f32>() / frame.len() as f32),
            (a, b) if b > a => {
                out.extend_from_slice(frame);
                out.extend(std::iter::repeat_n(0.0, b - a));
            }
            (_, b) => out.extend_from_slice(&frame[..b]),
        }
    }

    fn process(&mut self, input: &[f32]) -> Vec<f32> {
        let ic = self.in_channels;
        let frames = input.len() / ic;
        let mut out = Vec::with_capacity(
            (frames as f64 * self.out_rate as f64 / self.in_rate as f64 + 2.0) as usize
                * self.out_channels,
        );
        if self.in_rate == self.out_rate {
            for f in input.chunks_exact(ic) {
                self.map_channels(f, &mut out);
            }
            return out;
        }
        let step = self.in_rate as f64 / self.out_rate as f64;
        let mut tmp = vec![0.0f32; ic];
        while self.phase < frames as f64 - 1.0 + 1.0 {
            let idx = self.phase.floor();
            let frac = (self.phase - idx) as f32;
            let i0 = idx as isize - 1;
            let i1 = idx as isize;
            if i1 as usize >= frames {
                break;
            }
            for c in 0..ic {
                let a = if i0 < 0 { self.last[c] } else { input[i0 as usize * ic + c] };
                let b = input[i1 as usize * ic + c];
                tmp[c] = a + (b - a) * frac;
            }
            self.map_channels(&tmp, &mut out);
            self.phase += step;
        }
        self.phase -= frames as f64;
        if frames > 0 {
            self.last.copy_from_slice(&input[(frames - 1) * ic..frames * ic]);
        }
        out
    }
}

pub fn run_audio_decoder(shared: Arc<Shared>, rx: Receiver<Packet>) {
    let mut decoder: Option<(Vec<u8>, AacDecoder)> = None;
    let mut converter: Option<Converter> = None;
    let mut current_gen = u64::MAX;
    let mut stretcher: Option<(f64, crate::dsp::Stretcher)> = None;
    let mut stretch_pts: f64 = 0.0;
    let mut expected_pts: Option<f64> = None;
    let mut normalizer: Option<crate::dsp::Normalizer> = None;

    while let Ok(pkt) = rx.recv() {
        if shared.stopped() {
            break;
        }
        let epoch = shared.generation();
        if pkt.epoch != epoch {
            continue;
        }
        if pkt.epoch != current_gen {
            current_gen = pkt.epoch;
            converter = None;
            stretcher = None;
            expected_pts = None;
            if let Some((_, d)) = decoder.as_mut() {
                d.reset();
            }
        }
        if pkt.pts < shared.min_pts() - 0.05 {
            continue;
        }
        if shared.clock.is_running() && pkt.pts < shared.clock.now() - 0.5 {
            continue;
        }
        let Some(config) = pkt.audio_config.as_ref() else { continue };
        if decoder.as_ref().map(|(c, _)| c != config.as_ref()).unwrap_or(true) {
            let mut params = CodecParameters::new();
            params
                .for_codec(CODEC_TYPE_AAC)
                .with_extra_data(config.to_vec().into_boxed_slice());
            match AacDecoder::try_new(&params, &DecoderOptions::default()) {
                Ok(d) => decoder = Some((config.to_vec(), d)),
                Err(e) => {
                    log::error!("failed to create AAC decoder: {e}");
                    continue;
                }
            }
            converter = None;
        }
        let (_, dec) = decoder.as_mut().unwrap();
        let sym_pkt = SymPacket::new_from_slice(0, 0, 1024, &pkt.data);
        let buf = match dec.decode(&sym_pkt) {
            Ok(b) => b,
            Err(e) => {
                log::debug!("aac decode error: {e}");
                continue;
            }
        };
        let spec = *buf.spec();
        let mut sb = SampleBuffer::<f32>::new(buf.capacity() as u64, spec);
        sb.copy_interleaved_ref(buf);

        let (out_rate, out_channels) = loop {
            if let Some(f) = shared.audio.format() {
                break f;
            }
            if shared.audio_unavailable.load(Ordering::SeqCst) || shared.stopped() {
                break (0, 0);
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        if out_rate == 0 {
            continue;
        }
        let conv = converter.get_or_insert_with(|| {
            Converter::new(
                spec.rate,
                spec.channels.count(),
                out_rate,
                out_channels as usize,
            )
        });
        let mut samples = conv.process(sb.samples());
        if samples.is_empty() {
            continue;
        }
        let mode = crate::dsp::Normalize::from_u8(shared.normalize.load(Ordering::Relaxed));
        normalizer
            .get_or_insert_with(|| crate::dsp::Normalizer::new(out_rate, out_channels as usize))
            .process(&mut samples, mode);
        let in_secs = samples.len() as f64 / out_channels as f64 / out_rate as f64;
        let speed = shared.clock.speed();
        let (pts, samples, chunk_speed) = if (speed - 1.0).abs() < 1e-3 {
            stretcher = None;
            (pkt.pts, samples, 1.0)
        } else {
            let continuous = expected_pts.is_some_and(|e| (e - pkt.pts).abs() < 0.25);
            if stretcher.as_ref().is_none_or(|(s, _)| *s != speed) || !continuous {
                stretcher = Some((speed, crate::dsp::Stretcher::new(out_rate, out_channels as usize)));
                stretch_pts = pkt.pts;
            }
            let out = stretcher.as_mut().unwrap().1.process(&samples, speed);
            let pts = stretch_pts;
            stretch_pts += out.len() as f64 / out_channels as f64 / out_rate as f64 * speed;
            (pts, out, speed)
        };
        expected_pts = Some(pkt.pts + in_secs);
        if samples.is_empty() {
            continue;
        }
        let chunk = Chunk {
            epoch,
            pts,
            samples,
            pos: 0,
            speed: chunk_speed,
        };
        if !shared.audio.push(&shared, chunk) && shared.stopped() {
            break;
        }
    }
}
