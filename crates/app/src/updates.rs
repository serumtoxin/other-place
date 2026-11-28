use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use futures::StreamExt as _;
use gpui::{App, AsyncApp};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use crate::notify::Notifier;
use crate::runtime;
use crate::state::AppState;

const API: &str = "https://api.github.com/repos/serumtoxin/other-place";
const EVERY: Duration = Duration::from_secs(12 * 60 * 60);
const BUILD_EVERY: Duration = Duration::from_secs(60 * 60);

const BUILD: Option<&str> = option_env!("OTHER_PLACE_BUILD");

const ASSET: Option<&str> = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("other-place-linux-x86_64.tar.gz")
} else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
    Some("other-place-windows-x86_64.exe")
} else {
    None
};

pub fn build() -> Option<u64> {
    BUILD.and_then(|b| b.parse().ok())
}

pub fn installs() -> bool {
    build().is_some() && ASSET.is_some()
}

pub fn version_line() -> String {
    match build() {
        Some(n) => format!("Other Place {} (build {n})", env!("CARGO_PKG_VERSION")),
        None => format!("Other Place {}", env!("CARGO_PKG_VERSION")),
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    html_url: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize, Clone)]
struct Asset {
    name: String,
    url: String,
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

pub fn init(cx: &mut App) {
    let exe = std::env::current_exe().ok();
    if let Some(exe) = &exe {
        clean_up(exe);
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut told: Option<String> = None;
        loop {
            let on = cx.update(|cx| AppState::global(cx).read(cx).settings.notifications.check_updates).unwrap_or(false);
            if on {
                match build() {
                    Some(mine) => check_build(mine, exe.as_deref(), &mut told, cx).await,
                    None => check_release(&mut told, cx).await,
                }
            }
            cx.background_executor().timer(if build().is_some() { BUILD_EVERY } else { EVERY }).await;
        }
    })
    .detach();
}

async fn check_release(told: &mut Option<String>, cx: &mut AsyncApp) {
    let Some(release) = runtime::spawn(get_release(format!("{API}/releases/latest"), None)).await else {
        return;
    };
    let newer = parse(&release.tag_name).is_some_and(|v| Some(v) > parse(env!("CARGO_PKG_VERSION")));
    if !newer || told.as_deref() == Some(&release.tag_name) {
        return;
    }
    let version = release.tag_name.trim_start_matches('v').to_string();
    let _ = cx.update(|cx| {
        Notifier::global(cx).update(cx, |n, cx| {
            n.app_notice(
                format!("Other Place {version} is out"),
                format!("You have {}. Click to open the download page.", env!("CARGO_PKG_VERSION")),
                Some(release.html_url.clone()),
                cx,
            )
        })
    });
    *told = Some(release.tag_name);
}

async fn check_build(mine: u64, exe: Option<&Path>, told: &mut Option<String>, cx: &mut AsyncApp) {
    let token = cx.background_executor().spawn(async { github_token() }).await;
    let Some(release) = runtime::spawn(get_release(format!("{API}/releases/tags/dev"), token.clone())).await else {
        return;
    };
    let Some(latest) = release.name.as_deref().and_then(build_of) else {
        log::warn!("update check: the dev release has no build number");
        return;
    };
    let key = latest.to_string();
    if latest <= mine || told.as_deref() == Some(key.as_str()) {
        return;
    }
    *told = Some(key);

    let Some(asset) = ASSET.and_then(|name| release.assets.iter().find(|a| a.name == name)).cloned() else {
        let _ = cx.update(|cx| {
            Notifier::global(cx).update(cx, |n, cx| {
                n.app_notice(
                    format!("Other Place build {latest} is out"),
                    format!("You have build {mine}. Click to open the download page."),
                    Some(release.html_url.clone()),
                    cx,
                )
            })
        });
        return;
    };
    let installed = match exe {
        Some(exe) => {
            let exe = exe.to_path_buf();
            runtime::spawn(async move { install(exe, asset, token, latest).await }).await
        }
        None => Err(anyhow!("the program's location is unknown")),
    };
    let _ = cx.update(|cx| {
        Notifier::global(cx).update(cx, |n, cx| match installed {
            Ok(()) => {
                log::info!("update: installed build {latest}");
                n.restart_notice(
                    format!("Other Place build {latest} is ready"),
                    format!("You have build {mine}. Click to restart into the new one; it's also used the next time Other Place starts."),
                    exe.map(Path::to_path_buf),
                    cx,
                )
            }
            Err(e) => {
                log::warn!("update: build {latest} not installed: {e:#}");
                n.app_notice(
                    format!("Other Place build {latest} is out"),
                    format!("It couldn't be installed here: {e}. Click to open the download page."),
                    Some(release.html_url.clone()),
                    cx,
                )
            }
        })
    });
}

async fn get_release(url: String, token: Option<String>) -> Option<Release> {
    let mut request = runtime::http().get(url).header("Accept", "application/vnd.github+json");
    if let Some(token) = &token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.ok()?;
    if !response.status().is_success() {
        log::debug!("update check: HTTP {}", response.status());
        return None;
    }
    response.json().await.ok()
}

fn build_of(release_name: &str) -> Option<u64> {
    release_name.strip_prefix("Build ")?.trim().parse().ok()
}

fn github_token() -> Option<String> {
    for var in ["GH_TOKEN", "GITHUB_TOKEN"] {
        if let Ok(token) = std::env::var(var)
            && !token.trim().is_empty()
        {
            return Some(token.trim().to_string());
        }
    }
    let mut candidates = vec![PathBuf::from("gh")];
    if cfg!(windows) {
        candidates.extend(std::env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join("GitHub CLI").join("gh.exe")));
    } else {
        candidates.extend(["/usr/bin/gh", "/usr/local/bin/gh", "/opt/homebrew/bin/gh"].map(PathBuf::from));
        candidates.extend(dirs::home_dir().map(|h| h.join(".local/bin/gh")));
    }
    candidates.into_iter().find_map(|gh| {
        let mut command = Command::new(gh);
        command.args(["auth", "token", "--hostname", "github.com"]).stdin(Stdio::null()).stderr(Stdio::null());
        no_window(&mut command);
        let output = command.output().ok().filter(|o| o.status.success())?;
        let token = String::from_utf8(output.stdout).ok()?.trim().to_string();
        (!token.is_empty()).then_some(token)
    })
}

async fn install(exe: PathBuf, asset: Asset, token: Option<String>, build: u64) -> Result<()> {
    let download = sibling(&exe, ".download", "");
    let new = sibling(&exe, ".new", std::env::consts::EXE_SUFFIX);
    let result = async {
        fetch(&asset, token.as_deref(), &download).await?;
        let (download, new, exe) = (download.clone(), new.clone(), exe.clone());
        tokio::task::spawn_blocking(move || {
            unpack(&download, &new)?;
            verify(&new, build)?;
            replace(&exe, &new)
        })
        .await?
    }
    .await;
    let _ = fs::remove_file(&download);
    let _ = fs::remove_file(&new);
    result
}

async fn fetch(asset: &Asset, token: Option<&str>, to: &Path) -> Result<()> {
    static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
        reqwest::Client::builder()
            .user_agent(concat!("other-place/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(60))
            .build()
            .expect("HTTP client")
    });
    let mut request = CLIENT.get(&asset.url).header("Accept", "application/octet-stream");
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await?.error_for_status()?;
    let mut file = fs::File::create(to).context("can't write next to the program")?;
    let mut hash = Sha256::new();
    let mut len = 0u64;
    let mut body = response.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk?;
        hash.update(&chunk);
        len += chunk.len() as u64;
        file.write_all(&chunk)?;
    }
    file.sync_all()?;
    ensure!(len == asset.size, "the download stopped early");
    if let Some(want) = asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")) {
        let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        ensure!(got.eq_ignore_ascii_case(want), "the download is damaged");
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn unpack(download: &Path, new: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(fs::File::open(download)?));
    for entry in archive.entries()? {
        let mut entry = entry?;
        if entry.path()?.as_ref() == Path::new("other-place/other-place") {
            let mut out = fs::File::create(new)?;
            std::io::copy(&mut entry, &mut out)?;
            out.sync_all()?;
            fs::set_permissions(new, fs::Permissions::from_mode(0o755))?;
            return Ok(());
        }
    }
    bail!("the download has no program in it")
}

#[cfg(not(target_os = "linux"))]
fn unpack(download: &Path, new: &Path) -> Result<()> {
    fs::rename(download, new)?;
    Ok(())
}

fn verify(new: &Path, build: u64) -> Result<()> {
    let mut command = Command::new(new);
    command.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    no_window(&mut command);
    let mut child = command.spawn().context("the new build doesn't start")?;
    let deadline = Instant::now() + Duration::from_secs(30);
    while child.try_wait()?.is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            bail!("the new build doesn't answer");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut out = String::new();
    child.stdout.take().context("no output")?.read_to_string(&mut out)?;
    let out = out.trim();
    ensure!(out.starts_with("Other Place ") && out.ends_with(&format!("(build {build})")), "the download isn't build {build}");
    Ok(())
}

#[cfg(not(windows))]
fn replace(exe: &Path, new: &Path) -> Result<()> {
    fs::rename(new, exe).context("can't replace the program")
}

#[cfg(windows)]
fn replace(exe: &Path, new: &Path) -> Result<()> {
    let old = sibling(exe, ".old", std::env::consts::EXE_SUFFIX);
    let _ = fs::remove_file(&old);
    fs::rename(exe, &old).context("can't move the program aside")?;
    if let Err(e) = fs::rename(new, exe) {
        let _ = fs::rename(&old, exe);
        return Err(e).context("can't replace the program");
    }
    Ok(())
}

fn clean_up(exe: &Path) {
    let suffix = std::env::consts::EXE_SUFFIX;
    for path in [sibling(exe, ".old", suffix), sibling(exe, ".new", suffix), sibling(exe, ".download", "")] {
        if path.exists() {
            let _ = fs::remove_file(path);
        }
    }
}

fn sibling(exe: &Path, tag: &str, suffix: &str) -> PathBuf {
    let stem = exe.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "other-place".into());
    exe.with_file_name(format!("{stem}{tag}{suffix}"))
}

fn no_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    let _ = command;
}

fn parse(version: &str) -> Option<(u64, u64, u64)> {
    let core = version.trim().trim_start_matches('v').split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    Some((parts.next()??, parts.next().flatten().unwrap_or(0), parts.next().flatten().unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::{build_of, parse};

    #[test]
    fn versions_compare() {
        assert_eq!(parse("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse("0.10"), Some((0, 10, 0)));
        assert_eq!(parse("2.0.0-beta.1"), Some((2, 0, 0)));
        assert_eq!(parse("nightly"), None);
        assert!(parse("v0.10.0") > parse("0.9.9"));
    }

    #[test]
    fn build_numbers() {
        assert_eq!(build_of("Build 12"), Some(12));
        assert_eq!(build_of("Build 9"), build_of("Build 9 "));
        assert_eq!(build_of("v0.2.0"), None);
    }
}
