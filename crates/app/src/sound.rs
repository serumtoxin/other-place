use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

#[cfg(not(target_os = "macos"))]
mod output;

const ALERT_GAIN: f32 = 0.7;

pub fn options() -> &'static [(String, String)] {
    static OPTIONS: LazyLock<Vec<(String, String)>> = LazyLock::new(|| {
        let mut all = vec![("none".to_string(), "No sound".to_string())];
        all.extend(installed());
        all
    });
    &OPTIONS
}

pub fn choices() -> Vec<(gpui::SharedString, gpui::SharedString)> {
    options().iter().map(|(value, label)| (value.clone().into(), label.clone().into())).collect()
}

pub fn resolve(stored: &str) -> String {
    if stored.is_empty() || stored == "none" {
        return "none".into();
    }
    let options = options();
    if options.iter().any(|(value, _)| value == stored) {
        return stored.into();
    }
    let real = &options[1..];
    if real.is_empty() {
        return "none".into();
    }
    let place = crate::settings::SOUNDS.iter().skip(1).position(|s| *s == stored).unwrap_or(0);
    real[place % real.len()].0.clone()
}

pub fn source_note() -> &'static str {
    let found = options().len() > 1;
    if cfg!(target_os = "linux") {
        if found {
            "Sounds from your desktop's freedesktop sound theme"
        } else {
            "No sounds found: install sound-theme-freedesktop (a package of most distributions)"
        }
    } else if cfg!(target_os = "windows") {
        if found { "Sounds from the Media folder of Windows" } else { "No sounds found in the Media folder of Windows" }
    } else {
        ""
    }
}

pub fn play(name: &str) {
    let name = resolve(name);
    if name == "none" {
        return;
    }
    static LAST: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap();
        let map = last.get_or_insert_with(HashMap::new);
        if map.get(&name).is_some_and(|t| t.elapsed() < Duration::from_millis(1500)) {
            return;
        }
        map.insert(name.clone(), Instant::now());
    }
    let Some(path) = file_for(&name) else {
        log::warn!("sound {name} is not on this system");
        return;
    };
    #[cfg(target_os = "macos")]
    {
        let gain = format!("{ALERT_GAIN}");
        if let Err(e) = std::process::Command::new("afplay").args(["-v", &gain]).arg(&path).spawn() {
            log::warn!("failed to play {}: {e}", path.display());
        }
    }
    #[cfg(not(target_os = "macos"))]
    output::play_file(path, ALERT_GAIN);
}

#[cfg(target_os = "macos")]
fn installed() -> Vec<(String, String)> {
    crate::settings::SOUNDS.iter().skip(1).filter(|s| file_for(s).is_some()).map(|s| (s.to_string(), s.to_string())).collect()
}

#[cfg(target_os = "macos")]
fn file_for(name: &str) -> Option<std::path::PathBuf> {
    let path = std::path::PathBuf::from(format!("/System/Library/Sounds/{name}.aiff"));
    path.exists().then_some(path)
}

#[cfg(target_os = "linux")]
const SOUND_FILES: &[(&str, &str)] = &[
    ("message-new-instant", "New message"),
    ("message", "Message"),
    ("bell", "Bell"),
    ("complete", "Complete"),
    ("window-attention", "Attention"),
    ("service-login", "Login"),
    ("dialog-information", "Information"),
    ("device-added", "Device added"),
    ("power-plug", "Power plug"),
    ("camera-shutter", "Camera shutter"),
    ("network-connectivity-established", "Connected"),
    ("alarm-clock-elapsed", "Alarm clock"),
];

#[cfg(target_os = "windows")]
const SOUND_FILES: &[(&str, &str)] = &[
    ("Windows Notify Messaging", "Message"),
    ("Windows Notify System Generic", "Notification"),
    ("Windows Ding", "Ding"),
    ("Windows Notify Email", "Email"),
    ("Windows Notify Calendar", "Calendar"),
    ("Windows Message Nudge", "Nudge"),
    ("Windows Background", "Background"),
    ("Windows Balloon", "Balloon"),
    ("Windows Information Bar", "Information bar"),
    ("Windows Proximity Notification", "Proximity"),
    ("Windows Feed Discovered", "Feed"),
    ("chimes", "Chimes"),
    ("chord", "Chord"),
    ("ding", "Ding (classic)"),
    ("notify", "Notify (classic)"),
    ("tada", "Tada"),
];

#[cfg(not(target_os = "macos"))]
fn installed() -> Vec<(String, String)> {
    SOUND_FILES.iter().filter(|(stem, _)| file_for(stem).is_some()).map(|(stem, label)| (stem.to_string(), label.to_string())).collect()
}

#[cfg(target_os = "linux")]
fn file_for(stem: &str) -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let mut dirs: Vec<PathBuf> = Vec::new();
    match std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        Some(home) => dirs.push(home.into()),
        None => dirs.extend(::dirs::home_dir().map(|h| h.join(".local/share"))),
    }
    match std::env::var_os("XDG_DATA_DIRS").filter(|v| !v.is_empty()) {
        Some(list) => dirs.extend(std::env::split_paths(&list)),
        None => dirs.extend(["/usr/local/share", "/usr/share"].map(PathBuf::from)),
    }
    dirs.iter().find_map(|dir| {
        let folder = dir.join("sounds/freedesktop/stereo");
        ["oga", "ogg", "wav"].iter().map(|ext| folder.join(format!("{stem}.{ext}"))).find(|p| p.is_file())
    })
}

#[cfg(target_os = "windows")]
fn file_for(stem: &str) -> Option<std::path::PathBuf> {
    let root = std::env::var_os("SystemRoot").filter(|v| !v.is_empty()).unwrap_or_else(|| r"C:\Windows".into());
    let path = std::path::PathBuf::from(root).join("Media").join(format!("{stem}.wav"));
    path.is_file().then_some(path)
}

static TV: Mutex<bool> = Mutex::new(true);

pub fn sync_tv(player: &crate::settings::PlayerSettings) {
    *TV.lock().unwrap() = player.tv_static_sound;
}

pub fn play_static_at(volume: f32, muted: bool, channel: u32) {
    let enabled = *TV.lock().unwrap();
    if !enabled || muted || volume <= 0.0 {
        return;
    }
    let clicks = 3 + (channel as usize) % 3;
    let gain = 0.6 * volume.clamp(0.0, 1.0);
    #[cfg(target_os = "macos")]
    {
        let Some(dir) = crate::storage::cache_dir() else { return };
        let path = dir.join(format!("dial-v1-{clicks}.wav"));
        if !path.exists() {
            let _ = std::fs::create_dir_all(&dir);
            if std::fs::write(&path, dial_wav(clicks)).is_err() {
                return;
            }
        }
        let gain = format!("{gain:.3}");
        let _ = std::process::Command::new("afplay").args(["-v", &gain]).arg(&path).spawn();
    }
    #[cfg(not(target_os = "macos"))]
    output::play_wav(format!("dial-{clicks}"), gain, move || dial_wav(clicks));
}

fn dial_wav(clicks: usize) -> Vec<u8> {
    use std::f32::consts::TAU;
    const RATE: u32 = 44_100;
    let n = (RATE as f32 * 0.8) as usize;
    let detents: Vec<(f32, f32)> = (0..clicks)
        .map(|i| {
            let k = i as f32 / (clicks - 1).max(1) as f32;
            (0.36 * k.powf(1.5), if i + 1 == clicks { 1.0 } else { 0.7 })
        })
        .collect();
    let land = 0.42;
    let mut phase = 0.0f32;
    let mut samples = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / RATE as f32;
        let mut dial = 0.0;
        for &(at, amp) in &detents {
            let d = t - at;
            if d >= 0.0 && d < 0.05 {
                dial += amp * ((TAU * 2400.0 * d).sin() * (-d / 0.0015).exp() * 0.5 + (TAU * 420.0 * d).sin() * (-d / 0.008).exp() * 0.6);
            }
        }
        let glide = 150.0 + 70.0 * (t / land).min(1.0);
        phase += TAU * glide / RATE as f32;
        let hum_env = (t / 0.05).min(1.0) * (1.0 - ((t - land + 0.05) / 0.15).clamp(0.0, 1.0));
        let hum = (phase.sin() + (phase * 2.0).sin() * 0.2) * hum_env * 0.12;
        let c = t - land;
        let thoomp = if c > 0.0 {
            let ph = TAU * (55.0 * c + 55.0 * 0.06 * (1.0 - (-c / 0.06).exp()));
            (c / 0.006).min(1.0) * (-c / 0.16).exp() * (ph.sin() + (ph * 2.0).sin() * 0.25) * 0.8
        } else {
            0.0
        };
        let mix = dial + hum + thoomp;
        let tail = (((n - i) as f32) / (RATE as f32 * 0.02)).min(1.0);
        samples.push((mix.tanh() * tail * 0.85 * i16::MAX as f32) as i16);
    }
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}
