use std::collections::HashMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as DecodeError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

const MAX_PLAYING: usize = 4;
const MAX_SECONDS: usize = 20;
const DRAIN: Duration = Duration::from_millis(300);

struct Pcm {
    rate: u32,
    channels: usize,
    samples: Vec<f32>,
}

pub fn play_file(path: PathBuf, gain: f32) {
    let key = path.to_string_lossy().into_owned();
    spawn(key, gain, move || {
        let ext = path.extension().map(|e| e.to_string_lossy().into_owned());
        let file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        decode(Box::new(file), ext.as_deref())
    });
}

pub fn play_wav(key: String, gain: f32, make: impl FnOnce() -> Vec<u8> + Send + 'static) {
    spawn(key, gain, move || decode(Box::new(Cursor::new(make())), Some("wav")));
}

fn spawn(key: String, gain: f32, load: impl FnOnce() -> Result<Pcm, String> + Send + 'static) {
    static PLAYING: AtomicUsize = AtomicUsize::new(0);
    if PLAYING.fetch_add(1, Ordering::SeqCst) >= MAX_PLAYING {
        PLAYING.fetch_sub(1, Ordering::SeqCst);
        return;
    }
    let thread = std::thread::Builder::new().name("other-place-sound".into()).spawn(move || {
        static CACHE: Mutex<Option<HashMap<String, Arc<Pcm>>>> = Mutex::new(None);
        let cached = CACHE.lock().unwrap().get_or_insert_with(HashMap::new).get(&key).cloned();
        let result = match cached {
            Some(pcm) => Ok(pcm),
            None => load().map(|pcm| {
                let pcm = Arc::new(pcm);
                CACHE.lock().unwrap().get_or_insert_with(HashMap::new).insert(key.clone(), pcm.clone());
                pcm
            }),
        };
        match result.and_then(|pcm| output(&pcm, gain)) {
            Ok(()) => {}
            Err(e) => log::warn!("sound failed: {e}"),
        }
        PLAYING.fetch_sub(1, Ordering::SeqCst);
    });
    if let Err(e) = thread {
        PLAYING.fetch_sub(1, Ordering::SeqCst);
        log::warn!("sound failed: {e}");
    }
}

fn decode(source: Box<dyn MediaSource>, ext: Option<&str>) -> Result<Pcm, String> {
    let stream = MediaSourceStream::new(source, Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = ext {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(&hint, stream, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| format!("unknown audio format: {e}"))?;
    let mut format = probed.format;
    let track = format.default_track().ok_or("no audio in the file")?;
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("can't decode this audio: {e}"))?;
    let (mut rate, mut channels) = (0, 0);
    let mut samples: Vec<f32> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(DecodeError::IoError(_) | DecodeError::ResetRequired) => break,
            Err(e) => return Err(e.to_string()),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(DecodeError::DecodeError(_)) => continue,
            Err(e) => return Err(e.to_string()),
        };
        let spec = *decoded.spec();
        let mut buffer = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        buffer.copy_interleaved_ref(decoded);
        rate = spec.rate;
        channels = spec.channels.count();
        samples.extend_from_slice(buffer.samples());
        if channels > 0 && samples.len() > MAX_SECONDS * rate as usize * channels {
            break;
        }
    }
    if rate == 0 || channels == 0 || samples.is_empty() {
        return Err("the file has no sound".into());
    }
    Ok(Pcm { rate, channels, samples })
}

fn convert(pcm: &Pcm, rate: u32, channels: usize, gain: f32) -> Vec<f32> {
    let frames_in = pcm.samples.len() / pcm.channels;
    let frames_out = (frames_in as u64 * rate as u64 / pcm.rate as u64) as usize;
    let step = pcm.rate as f64 / rate as f64;
    let at = |frame: usize, channel: usize| pcm.samples[frame * pcm.channels + channel];
    let mut out = Vec::with_capacity(frames_out * channels);
    for i in 0..frames_out {
        let pos = i as f64 * step;
        let (a, b) = (pos as usize, (pos as usize + 1).min(frames_in - 1));
        let frac = (pos - a as f64) as f32;
        let sample = |channel: usize| at(a, channel) + (at(b, channel) - at(a, channel)) * frac;
        for c in 0..channels {
            let value = if channels == 1 {
                (0..pcm.channels).map(sample).sum::<f32>() / pcm.channels as f32
            } else if pcm.channels == 1 {
                sample(0)
            } else if c < pcm.channels {
                sample(c)
            } else {
                0.0
            };
            out.push(value * gain);
        }
    }
    out
}

fn output(pcm: &Pcm, gain: f32) -> Result<(), String> {
    let device = cpal::default_host().default_output_device().ok_or("no audio output device")?;
    let supported = device.default_output_config().map_err(|e| format!("no audio output config: {e}"))?;
    let config: cpal::StreamConfig = supported.config();
    let samples = convert(pcm, config.sample_rate.0, config.channels as usize, gain);
    let seconds = samples.len() as f64 / (config.sample_rate.0 as f64 * config.channels as f64);
    let done = Arc::new(AtomicBool::new(false));
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => stream::<f32>(&device, &config, samples, done.clone()),
        cpal::SampleFormat::I16 => stream::<i16>(&device, &config, samples, done.clone()),
        cpal::SampleFormat::U16 => stream::<u16>(&device, &config, samples, done.clone()),
        cpal::SampleFormat::I32 => stream::<i32>(&device, &config, samples, done.clone()),
        other => return Err(format!("unsupported audio output format {other:?}")),
    }
    .map_err(|e| format!("can't open the audio output: {e}"))?;
    stream.play().map_err(|e| format!("can't start the audio output: {e}"))?;
    let give_up = Instant::now() + Duration::from_secs_f64(seconds + 2.0);
    while !done.load(Ordering::Acquire) && Instant::now() < give_up {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(DRAIN);
    Ok(())
}

fn stream<T>(device: &cpal::Device, config: &cpal::StreamConfig, samples: Vec<f32>, done: Arc<AtomicBool>) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let mut at = 0;
    device.build_output_stream(
        config,
        move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
            let n = out.len().min(samples.len() - at);
            for (o, s) in out[..n].iter_mut().zip(&samples[at..at + n]) {
                *o = T::from_sample(*s);
            }
            out[n..].fill(<T as cpal::Sample>::EQUILIBRIUM);
            at += n;
            if at >= samples.len() {
                done.store(true, Ordering::Release);
            }
        },
        |e| log::warn!("audio output error: {e}"),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_channel_change_wav() {
        let pcm = decode(Box::new(Cursor::new(super::super::dial_wav(3))), Some("wav")).unwrap();
        assert_eq!((pcm.rate, pcm.channels), (44_100, 1));
        assert_eq!(pcm.samples.len(), (44_100.0 * 0.8) as usize);
        assert!(pcm.samples.iter().any(|s| s.abs() > 0.1));
    }

    #[test]
    fn fits_the_device() {
        let pcm = Pcm { rate: 22_050, channels: 1, samples: vec![0.5; 2205] };
        let out = convert(&pcm, 44_100, 2, 0.5);
        assert_eq!(out.len(), 4410 * 2);
        assert!(out.iter().all(|s| (*s - 0.25).abs() < 1e-6));
        let stereo = Pcm { rate: 44_100, channels: 2, samples: vec![1.0, 0.0, 1.0, 0.0] };
        assert_eq!(convert(&stereo, 44_100, 1, 1.0), vec![0.5, 0.5]);
    }
}
