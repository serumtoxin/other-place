use std::fs::{self, File};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Mutex, RwLock};

const KEEP_RUNS: usize = 4;
const KEEP_CRASHES: usize = 10;
const MAX_BYTES: u64 = 8 << 20;

struct Tee {
    stderr: env_logger::Logger,
    file: Mutex<Option<(File, u64)>>,
}

static IDENTITY: RwLock<Vec<String>> = RwLock::new(Vec::new());

pub fn dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let base = dirs::home_dir().map(|h| h.join("Library/Logs/Other Place"));
    #[cfg(not(target_os = "macos"))]
    let base = dirs::state_dir().or_else(dirs::data_local_dir).map(|d| d.join("Other Place").join("logs"));
    let dir = base?;
    fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

pub fn init() {
    let stderr = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info,naga=warn,blade_graphics=warn")).build();
    let max = stderr.filter();
    let file = dir().and_then(|dir| {
        rotate(&dir);
        let mut file = File::create(dir.join("other-place.log")).ok()?;
        let head = format!(
            "{} on {} {}, started {}\n",
            crate::updates::version_line(),
            std::env::consts::OS,
            std::env::consts::ARCH,
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S %:z"),
        );
        file.write_all(head.as_bytes()).ok()?;
        Some((file, head.len() as u64))
    });
    if log::set_boxed_logger(Box::new(Tee { stderr, file: Mutex::new(file) })).is_ok() {
        log::set_max_level(max);
    }
    crash_notes();
}

pub fn set_identity(names: &[&str]) {
    let mut identity = IDENTITY.write().unwrap_or_else(|e| e.into_inner());
    for name in names {
        let name = name.trim().to_ascii_lowercase();
        if name.chars().count() >= 3 && !identity.contains(&name) {
            identity.push(name);
        }
    }
    identity.sort_by_key(|n| std::cmp::Reverse(n.len()));
}

impl log::Log for Tee {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        self.stderr.enabled(metadata)
    }

    fn log(&self, record: &log::Record) {
        if !self.stderr.matches(record) {
            return;
        }
        self.stderr.log(record);
        let mut file = self.file.lock().unwrap_or_else(|e| e.into_inner());
        let Some((f, written)) = file.as_mut() else { return };
        if *written >= MAX_BYTES {
            return;
        }
        let mut line = format!(
            "{} {:<5} {}: {}\n",
            chrono::Local::now().format("%H:%M:%S%.3f"),
            record.level(),
            record.target(),
            scrub(&record.args().to_string()),
        );
        *written += line.len() as u64;
        if *written >= MAX_BYTES {
            line.push_str("(log full; nothing more is written this run)\n");
        }
        let _ = f.write_all(line.as_bytes());
    }

    fn flush(&self) {
        if let Some((f, _)) = self.file.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = f.flush();
        }
    }
}

fn rotate(dir: &std::path::Path) {
    let name = |i: usize| dir.join(if i == 0 { "other-place.log".to_string() } else { format!("other-place.{i}.log") });
    let _ = fs::remove_file(name(KEEP_RUNS));
    for i in (0..KEEP_RUNS).rev() {
        let _ = fs::rename(name(i), name(i + 1));
    }
}

fn crash_notes() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let what = scrub(&info.to_string());
        log::error!("crashed: {what}");
        if let Some(dir) = dir() {
            let now = chrono::Local::now();
            let thread = std::thread::current();
            let note = format!(
                "{} crashed\nwhen: {}\nsystem: {} {}\nthread: {}\n\n{what}\n\n{}\n",
                crate::updates::version_line(),
                now.format("%Y-%m-%d %H:%M:%S %:z"),
                std::env::consts::OS,
                std::env::consts::ARCH,
                thread.name().unwrap_or("unnamed"),
                scrub(&std::backtrace::Backtrace::force_capture().to_string()),
            );
            let _ = fs::write(dir.join(format!("crash-{}.txt", now.format("%Y%m%d-%H%M%S"))), note);
            let mut old: Vec<PathBuf> = fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("crash-"))
                .map(|e| e.path())
                .collect();
            old.sort();
            for path in &old[..old.len().saturating_sub(KEEP_CRASHES)] {
                let _ = fs::remove_file(path);
            }
        }
        log::logger().flush();
        previous(info);
    }));
}

pub fn scrub(text: &str) -> String {
    let mut out = text.to_string();
    if let Some(home) = dirs::home_dir().and_then(|h| h.to_str().map(str::to_string))
        && home.len() > 1
    {
        out = out.replace(&home, "~");
    }
    out = strip_queries(&out);
    out = redact_after(&out, &["bearer ", "oauth ", "oauth:", "token=", "access_token\":\"", "refresh_token\":\""]);
    out = redact_words(&out);
    let identity = IDENTITY.read().unwrap_or_else(|e| e.into_inner());
    for name in identity.iter() {
        out = replace_ignoring_case(&out, name, "[you]");
    }
    out
}

fn strip_queries(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let next = |s: &str| [s.find("http://"), s.find("https://")].into_iter().flatten().min();
    while let Some(start) = next(rest) {
        out.push_str(&rest[..start]);
        let url_len = rest[start..].find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')')).unwrap_or(rest.len() - start);
        let url = &rest[start..start + url_len];
        match url.find(['?', '#']) {
            Some(cut) => {
                out.push_str(&url[..cut]);
                out.push_str("?…");
            }
            None => out.push_str(url),
        }
        rest = &rest[start + url_len..];
    }
    out.push_str(rest);
    out
}

fn redact_after(text: &str, keys: &[&str]) -> String {
    let mut out = text.to_string();
    for key in keys {
        let mut from = 0;
        loop {
            let lower = out.to_ascii_lowercase();
            let Some(at) = lower[from..].find(key).map(|i| from + i + key.len()) else { break };
            let end = out[at..].find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '&')).map_or(out.len(), |i| at + i);
            if end > at {
                out.replace_range(at..end, "[redacted]");
            }
            from = at + if end > at { "[redacted]".len() } else { 0 };
            if from >= out.len() {
                break;
            }
        }
    }
    out
}

fn redact_words(text: &str) -> String {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let start = rest.find(|c: char| is_word(c) || c == '@').unwrap_or(rest.len());
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let len = rest.find(|c: char| !(is_word(c) || matches!(c, '.' | '@' | '+'))).unwrap_or(rest.len());
        let word = &rest[..len];
        rest = &rest[len..];
        if let Some((name, domain)) = word.split_once('@')
            && !name.is_empty()
            && domain.contains('.')
            && !domain.ends_with('.')
        {
            out.push_str("[email]");
            continue;
        }
        let mut first = true;
        for part in word.split('.') {
            if !first {
                out.push('.');
            }
            first = false;
            let letters = part.chars().filter(|c| c.is_ascii_alphabetic()).count();
            let digits = part.chars().filter(|c| c.is_ascii_digit()).count();
            if part.len() >= 24 && letters > 0 && digits > 0 {
                out.push_str("[redacted]");
            } else {
                out.push_str(part);
            }
        }
    }
    out
}

fn replace_ignoring_case(text: &str, lower_needle: &str, with: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (at, _) in lower.match_indices(lower_needle) {
        out.push_str(&text[last..at]);
        out.push_str(with);
        last = at + lower_needle.len();
    }
    out.push_str(&text[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_addresses_lose_their_queries() {
        assert_eq!(
            strip_queries("GET https://usher.ttvnw.net/api/channel/hls/x.m3u8?sig=abc&token=def failed"),
            "GET https://usher.ttvnw.net/api/channel/hls/x.m3u8?… failed"
        );
        assert_eq!(strip_queries("no address here"), "no address here");
        assert_eq!(strip_queries("(http://a.b/c#frag)"), "(http://a.b/c?…)");
    }

    #[test]
    fn secrets_and_emails_are_replaced() {
        let s = scrub("Authorization: Bearer 0123456789abcdefghijklmnopqrst and oauth:xyz");
        assert!(!s.contains("0123456789abcdefghij"), "{s}");
        assert!(!s.contains("xyz"), "{s}");
        assert_eq!(redact_words("mail me at someone@example.com please"), "mail me at [email] please");
        assert_eq!(redact_words("token 3k9x0q2m8z7w1v6u5t4s3r2p1o9n"), "token [redacted]");
        assert_eq!(redact_words("1080p60 at 6000 kbps @somebody"), "1080p60 at 6000 kbps @somebody");
        assert_eq!(redact_after(r#"{"access_token":"abc123","x":1}"#, &["access_token\":\""]), r#"{"access_token":"[redacted]","x":1}"#);
    }

    #[test]
    fn the_account_is_left_out() {
        set_identity(&["ExampleUser", "12345678"]);
        assert_eq!(scrub("logged in as exampleuser (id 12345678)"), "logged in as [you] (id [you])");
    }
}
