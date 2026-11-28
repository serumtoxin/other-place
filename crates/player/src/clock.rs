use std::time::Instant;

use parking_lot::Mutex;

const MAX_AUDIO_EXTRAPOLATION: f64 = 0.25;

#[derive(Debug)]
struct State {
    running: bool,
    base: f64,
    started_at: Instant,
    audio_driven: bool,
    audio_time: Option<(f64, Instant)>,
    speed: f64,
}

#[derive(Debug)]
pub struct Clock {
    state: Mutex<State>,
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State {
                running: false,
                base: 0.0,
                started_at: Instant::now(),
                audio_driven: false,
                audio_time: None,
                speed: 1.0,
            }),
        }
    }

    pub fn now(&self) -> f64 {
        let s = self.state.lock();
        Self::now_locked(&s)
    }

    fn now_locked(s: &State) -> f64 {
        if !s.running {
            return s.base;
        }
        if s.audio_driven {
            if let Some((t, at)) = s.audio_time {
                return t + (at.elapsed().as_secs_f64() * s.speed).min(MAX_AUDIO_EXTRAPOLATION);
            }
            return s.base;
        }
        s.base + s.started_at.elapsed().as_secs_f64() * s.speed
    }

    pub fn is_running(&self) -> bool {
        self.state.lock().running
    }

    pub fn reset(&self, at: f64, audio_driven: bool) {
        let mut s = self.state.lock();
        s.running = false;
        s.base = at;
        s.audio_driven = audio_driven;
        s.audio_time = None;
    }

    pub fn start(&self) {
        let mut s = self.state.lock();
        if !s.running {
            s.running = true;
            s.started_at = Instant::now();
            s.audio_time = None;
        }
    }

    pub fn start_at(&self, at: f64) {
        let mut s = self.state.lock();
        s.base = at;
        s.running = true;
        s.started_at = Instant::now();
        s.audio_time = None;
    }

    pub fn pause(&self) {
        let mut s = self.state.lock();
        if s.running {
            s.base = Self::now_locked(&s);
            s.running = false;
            s.audio_time = None;
        }
    }

    pub fn speed(&self) -> f64 {
        self.state.lock().speed
    }

    pub fn set_speed(&self, speed: f64) {
        let mut s = self.state.lock();
        if s.speed != speed {
            s.base = Self::now_locked(&s);
            s.started_at = Instant::now();
            s.audio_time = s.audio_time.map(|_| (s.base, Instant::now()));
            s.speed = speed;
        }
    }

    pub fn set_audio_driven(&self, audio_driven: bool) {
        let mut s = self.state.lock();
        if s.audio_driven != audio_driven {
            s.base = Self::now_locked(&s);
            s.started_at = Instant::now();
            s.audio_driven = audio_driven;
            s.audio_time = None;
        }
    }

    pub fn update_audio(&self, t: f64) {
        let mut s = self.state.lock();
        if s.running && s.audio_driven {
            s.audio_time = Some((t, Instant::now()));
            s.base = t;
        }
    }
}
