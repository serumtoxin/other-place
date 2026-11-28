pub struct Stretcher {
    channels: usize,
    win: usize,
    hop: usize,
    search: usize,
    input: Vec<f32>,
    pos: f64,
    tail: Vec<f32>,
    reference: Vec<f32>,
    fade: Vec<f32>,
}

impl Stretcher {
    pub fn new(rate: u32, channels: usize) -> Self {
        let win = ((rate as usize) / 25).max(64) & !1;
        let hop = win / 2;
        let search = (rate as usize) / 100;
        let fade = (0..hop).map(|i| (std::f32::consts::FRAC_PI_2 * (i as f32 + 0.5) / hop as f32).sin().powi(2)).collect();
        Self { channels, win, hop, search, input: Vec::new(), pos: 0.0, tail: Vec::new(), reference: Vec::new(), fade }
    }

    fn frames(&self) -> usize {
        self.input.len() / self.channels
    }

    fn mono(&self, start: usize, len: usize) -> Vec<f32> {
        let ch = self.channels;
        (start..start + len)
            .map(|f| self.input[f * ch..f * ch + ch].iter().sum::<f32>())
            .collect()
    }

    fn best_start(&self, nominal: usize) -> usize {
        if self.reference.is_empty() {
            return nominal;
        }
        let lo = nominal.saturating_sub(self.search);
        let hi = nominal + self.search;
        let n = self.hop;
        let cand = self.mono(lo, hi - lo + n);
        let reference = &self.reference;
        let mut best = (f32::MIN, nominal);
        for off in (0..=hi - lo).step_by(2) {
            let seg = &cand[off..off + n];
            let (mut dot, mut energy) = (0.0f32, 1e-9f32);
            for i in (0..n).step_by(2) {
                dot += seg[i] * reference[i];
                energy += seg[i] * seg[i];
            }
            let score = dot / energy.sqrt();
            if score > best.0 {
                best = (score, lo + off);
            }
        }
        best.1
    }

    pub fn process(&mut self, input: &[f32], speed: f64) -> Vec<f32> {
        self.input.extend_from_slice(input);
        let ch = self.channels;
        let mut out = Vec::new();
        loop {
            let nominal = self.pos.round() as usize;
            if nominal < self.search || nominal + self.search + self.win + self.hop > self.frames() {
                if nominal < self.search && self.frames() > self.search + self.win + self.hop {
                    self.pos = self.search as f64;
                    continue;
                }
                break;
            }
            let start = self.best_start(nominal);
            for i in 0..self.hop {
                let (fi, fo) = (self.fade[i], 1.0 - self.fade[i]);
                for c in 0..ch {
                    let g = self.input[(start + i) * ch + c];
                    let t = self.tail.get(i * ch + c).copied().unwrap_or(0.0);
                    out.push(if self.tail.is_empty() { g } else { g * fi + t * fo });
                }
            }
            self.tail = self.input[(start + self.hop) * ch..(start + self.win) * ch].to_vec();
            self.reference = self.mono(start + self.hop, self.hop);
            self.pos += self.hop as f64 * speed;
            let keep_from = (self.pos as usize).saturating_sub(self.search);
            if keep_from > 4 * self.win {
                self.input.drain(..keep_from * ch);
                self.pos -= keep_from as f64;
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Normalize {
    Off,
    Light,
    Strong,
}

impl Normalize {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Normalize::Light,
            2 => Normalize::Strong,
            _ => Normalize::Off,
        }
    }
}

pub struct Normalizer {
    rate: f32,
    channels: usize,
    power: f32,
    gain: f32,
}

const TARGET_RMS: f32 = 0.12;

impl Normalizer {
    pub fn new(rate: u32, channels: usize) -> Self {
        Self { rate: rate as f32, channels, power: TARGET_RMS * TARGET_RMS, gain: 1.0 }
    }

    pub fn process(&mut self, samples: &mut [f32], mode: Normalize) {
        if mode == Normalize::Off {
            self.gain = 1.0;
            return;
        }
        let (max_gain, power_secs, gain_secs) = match mode {
            Normalize::Light => (2.0f32, 3.0f32, 2.0f32),
            _ => (4.0, 1.5, 0.8),
        };
        let a_pow = 1.0 - (-1.0 / (power_secs * self.rate)).exp();
        let a_gain = 1.0 - (-1.0 / (gain_secs * self.rate)).exp();
        for frame in samples.chunks_mut(self.channels) {
            let ms = frame.iter().map(|s| s * s).sum::<f32>() / self.channels as f32;
            self.power += (ms - self.power) * a_pow;
            let rms = self.power.sqrt().max(0.01);
            let want = (TARGET_RMS / rms).clamp(1.0 / max_gain, max_gain);
            self.gain += (want - self.gain) * a_gain;
            for s in frame {
                let x = *s * self.gain;
                *s = if x.abs() <= 0.8 { x } else { x.signum() * (0.8 + 0.2 * ((x.abs() - 0.8) / 0.2).tanh()) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stretch_changes_length_not_pitch_rate() {
        let rate = 48_000;
        let tone: Vec<f32> = (0..rate * 2).map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 0.5).collect();
        for speed in [0.5, 1.5, 2.0] {
            let mut s = Stretcher::new(rate as u32, 1);
            let mut out = Vec::new();
            for chunk in tone.chunks(1024) {
                out.extend(s.process(chunk, speed));
            }
            let expected = tone.len() as f64 / speed;
            let ratio = out.len() as f64 / expected;
            assert!((0.9..1.1).contains(&ratio), "speed {speed}: got {} expected {expected}", out.len());
            let crossings = out.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f64;
            let hz = crossings / (out.len() as f64 / rate as f64);
            assert!((hz - 440.0).abs() < 25.0, "speed {speed}: {hz} Hz");
        }
    }

    #[test]
    fn normalizer_boosts_quiet_audio() {
        let mut n = Normalizer::new(48_000, 1);
        let mut quiet: Vec<f32> = (0..48_000 * 6).map(|i| (i as f32 * 0.05).sin() * 0.02).collect();
        n.process(&mut quiet, Normalize::Strong);
        let tail_rms = (quiet[quiet.len() - 4800..].iter().map(|s| s * s).sum::<f32>() / 4800.0).sqrt();
        assert!(tail_rms > 0.04, "rms {tail_rms}");
    }
}
