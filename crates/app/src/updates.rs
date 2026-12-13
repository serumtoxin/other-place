use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail, ensure};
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
} else if cfg!(target_os = "macos") {
    Some("other-place-macos-universal.zip")
} else {
    None
};

pub fn build() -> Option<u64> {
    BUILD.and_then(|b| b.parse().ok())
}

pub fn installs() -> bool {
    ASSET.is_some() && current_install_target().is_some()
}

pub fn version_line() -> String {
    match build() {
        Some(n) => format!("Other Place {} (build {n})", env!("CARGO_PKG_VERSION")),
        None => format!("Other Place {}", env!("CARGO_PKG_VERSION")),
    }
}

#[derive(Clone, Debug)]
pub enum UpdateTarget {
    Build { latest: u64 },
    Release { latest: String },
}

#[derive(Clone, Debug)]
enum InstallTarget {
    #[cfg(not(target_os = "macos"))]
    Exe(PathBuf),
    #[cfg(target_os = "macos")]
    AppBundle { bundle: PathBuf },
}

#[derive(Clone)]
pub struct AvailableUpdate {
    pub target: UpdateTarget,
    pub label: String,
    pub current_label: String,
    pub html_url: String,
    asset: Option<Asset>,
    token: Option<String>,
    install_target: Option<InstallTarget>,
}

impl AvailableUpdate {
    pub fn can_install(&self) -> bool {
        self.asset.is_some() && self.install_target.is_some()
    }

    pub fn title(&self) -> String {
        format!("Other Place {} is available", self.label)
    }

    pub fn prompt_body(&self) -> String {
        if self.can_install() {
            format!("You're on {}. Update now to download and restart into the new version.", self.current_label)
        } else {
            format!("You're on {}. Open the download page to get the new version.", self.current_label)
        }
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
    if let Some(target) = current_install_target() {
        clean_up(&target);
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut told: Option<String> = None;
        loop {
            let on = cx.update(|cx| AppState::global(cx).read(cx).settings.notifications.check_updates);
            if on {
                if let Some((key, update)) = fetch_available_update(cx).await {
                    if told.as_deref() != Some(key.as_str()) {
                        told = Some(key);
                        let _ = cx.update(|cx| {
                            Notifier::global(cx).update(cx, |n, cx| n.update_available(update, cx));
                        });
                    }
                }
            }
            cx.background_executor().timer(if build().is_some() { BUILD_EVERY } else { EVERY }).await;
        }
    })
    .detach();
}

/// Manually check for updates from Settings, always giving feedback.
pub fn check_now(cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        match fetch_available_update(cx).await {
            Some((_, update)) => {
                let _ = cx.update(|cx| {
                    Notifier::global(cx).update(cx, |n, cx| n.update_available(update, cx));
                });
            }
            None => {
                let current = version_line();
                let _ = cx.update(|cx| {
                    Notifier::global(cx).update(cx, |n, cx| {
                        n.app_notice("You're up to date".into(), format!("{current} is the latest available."), None, cx);
                    });
                });
            }
        }
    })
    .detach();
}

static INSTALLING: AtomicBool = AtomicBool::new(false);

/// Downloads, verifies, installs an available update in-app, and restarts into it.
pub fn start_install(update: AvailableUpdate, toast_id: u64, cx: &mut App) {
    let Some(asset) = update.asset.clone() else {
        cx.open_url(&update.html_url);
        return;
    };
    let Some(install_target) = update.install_target.clone() else {
        cx.open_url(&update.html_url);
        return;
    };
    if INSTALLING.swap(true, Ordering::AcqRel) {
        return;
    }

    cx.spawn(async move |cx: &mut AsyncApp| {
        let _ = cx.update(|cx| {
            Notifier::global(cx).update(cx, |n, cx| {
                n.set_update_progress(
                    toast_id,
                    format!("Updating to {}…", update.label),
                    "Starting download…".into(),
                    cx,
                );
            });
        });

        let (tx, mut rx) = futures::channel::mpsc::unbounded::<String>();
        let progress_cx = cx.clone();
        let label_for_progress = update.label.clone();
        let progress_task = cx.spawn(async move |_| {
            while let Some(status) = rx.next().await {
                let _ = progress_cx.update(|cx| {
                    Notifier::global(cx).update(cx, |n, cx| {
                        n.set_update_progress(toast_id, format!("Updating to {label_for_progress}…"), status, cx);
                    });
                });
            }
        });

        let target = update.target.clone();
        let token = update.token.clone();
        let installed = runtime::spawn(async move { install(install_target, asset, token, target, tx).await }).await;
        drop(progress_task);

        let _ = cx.update(|cx| match installed {
            Ok(restart_path) => {
                log::info!("update: installed {}; restarting into {}", update.label, restart_path.display());
                Notifier::global(cx).update(cx, |n, cx| {
                    n.set_update_progress(toast_id, format!("Updated to {}", update.label), "Restarting Other Place…".into(), cx);
                });
                cx.set_restart_path(restart_path);
                cx.restart();
            }
            Err(e) => {
                INSTALLING.store(false, Ordering::Release);
                log::warn!("update: {} not installed: {e:#}", update.label);
                Notifier::global(cx).update(cx, |n, cx| {
                    n.set_update_failed(
                        toast_id,
                        format!("Couldn't install {}", update.label),
                        format!("{e}"),
                        update,
                        cx,
                    );
                });
            }
        });
    })
    .detach();
}

async fn fetch_available_update(cx: &mut AsyncApp) -> Option<(String, AvailableUpdate)> {
    match build() {
        Some(mine) => check_build(mine, cx).await,
        None => check_release().await,
    }
}

async fn check_release() -> Option<(String, AvailableUpdate)> {
    let release = runtime::spawn(get_release(format!("{API}/releases/latest"), None)).await?;
    let newer = parse(&release.tag_name).is_some_and(|v| Some(v) > parse(env!("CARGO_PKG_VERSION")));
    if !newer {
        return None;
    }
    let version = release.tag_name.trim_start_matches('v').to_string();
    let asset = ASSET.and_then(|name| release.assets.iter().find(|a| a.name == name)).cloned();
    let update = AvailableUpdate {
        target: UpdateTarget::Release { latest: version.clone() },
        label: version,
        current_label: env!("CARGO_PKG_VERSION").to_string(),
        html_url: release.html_url,
        asset,
        token: None,
        install_target: current_install_target(),
    };
    Some((release.tag_name, update))
}

async fn check_build(mine: u64, cx: &mut AsyncApp) -> Option<(String, AvailableUpdate)> {
    let token = cx.background_executor().spawn(async { github_token() }).await;
    let release = runtime::spawn(get_release(format!("{API}/releases/tags/dev"), token.clone())).await?;
    let Some(latest) = release.name.as_deref().and_then(build_of) else {
        log::warn!("update check: the dev release has no build number");
        return None;
    };
    if latest <= mine {
        return None;
    }
    let asset = ASSET.and_then(|name| release.assets.iter().find(|a| a.name == name)).cloned();
    let update = AvailableUpdate {
        target: UpdateTarget::Build { latest },
        label: format!("build {latest}"),
        current_label: format!("build {mine}"),
        html_url: release.html_url,
        asset,
        token,
        install_target: current_install_target(),
    };
    Some((latest.to_string(), update))
}

fn current_install_target() -> Option<InstallTarget> {
    let exe = std::env::current_exe().ok()?;
    #[cfg(target_os = "macos")]
    {
        let bundle = app_bundle_for(&exe)?;
        Some(InstallTarget::AppBundle { bundle })
    }
    #[cfg(not(target_os = "macos"))]
    {
        Some(InstallTarget::Exe(exe))
    }
}

#[cfg(any(target_os = "macos", test))]
fn app_bundle_for(exe: &Path) -> Option<PathBuf> {
    // Expect `<bundle>.app/Contents/MacOS/<binary>`
    let macos = exe.parent()?;
    if macos.file_name()?.to_str()? != "MacOS" {
        return None;
    }
    let contents = macos.parent()?;
    if contents.file_name()?.to_str()? != "Contents" {
        return None;
    }
    let bundle = contents.parent()?;
    (bundle.extension()?.to_str()? == "app").then(|| bundle.to_path_buf())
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

#[cfg(not(target_os = "macos"))]
async fn install(
    install_target: InstallTarget,
    asset: Asset,
    token: Option<String>,
    target: UpdateTarget,
    progress: futures::channel::mpsc::UnboundedSender<String>,
) -> Result<PathBuf> {
    let InstallTarget::Exe(exe) = install_target;
    let download = sibling(&exe, ".download", "");
    let new = sibling(&exe, ".new", std::env::consts::EXE_SUFFIX);
    let result = async {
        fetch(&asset, token.as_deref(), &download, &progress).await?;
        let _ = progress.unbounded_send("Verifying & installing…".into());
        let (download, new, exe) = (download.clone(), new.clone(), exe.clone());
        tokio::task::spawn_blocking(move || {
            unpack(&download, &new, &exe)?;
            verify(&new, &target)?;
            replace(&exe, &new)?;
            Ok(exe)
        })
        .await?
    }
    .await;
    let _ = fs::remove_file(&download);
    let _ = fs::remove_file(&new);
    result
}

#[cfg(target_os = "macos")]
async fn install(
    install_target: InstallTarget,
    asset: Asset,
    token: Option<String>,
    target: UpdateTarget,
    progress: futures::channel::mpsc::UnboundedSender<String>,
) -> Result<PathBuf> {
    let InstallTarget::AppBundle { bundle } = install_target;
    let parent = bundle.parent().ok_or_else(|| anyhow::anyhow!("can't determine app folder"))?;
    let name = bundle.file_name().ok_or_else(|| anyhow::anyhow!("invalid app bundle path"))?.to_string_lossy().into_owned();
    let download = parent.join(format!(".{name}.download.zip"));
    let stage = parent.join(format!(".{name}.stage"));
    let result = async {
        fetch(&asset, token.as_deref(), &download, &progress).await?;
        let _ = progress.unbounded_send("Verifying & installing…".into());
        let (download, stage, bundle) = (download.clone(), stage.clone(), bundle.clone());
        tokio::task::spawn_blocking(move || {
            let _ = fs::remove_dir_all(&stage);
            fs::create_dir_all(&stage).context("can't write next to the app")?;
            let status = Command::new("/usr/bin/ditto")
                .args(["-x", "-k"])
                .arg(&download)
                .arg(&stage)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .status()
                .context("failed to run ditto to unpack update")?;
            ensure!(status.success(), "failed to unpack the macOS update archive");

            let staged_app = find_app_bundle(&stage).ok_or_else(|| anyhow::anyhow!("the download has no .app bundle in it"))?;
            let _ = Command::new("/usr/bin/xattr")
                .args(["-dr", "com.apple.quarantine"])
                .arg(&staged_app)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();

            let staged_exe = staged_app.join("Contents/MacOS/other-place");
            verify(&staged_exe, &target)?;

            let backup = parent_sibling(&bundle, ".old");
            let _ = fs::remove_dir_all(&backup);
            fs::rename(&bundle, &backup).context("can't move current app aside (check folder permissions)")?;
            if let Err(e) = fs::rename(&staged_app, &bundle) {
                let _ = fs::rename(&backup, &bundle);
                return Err(e).context("can't replace the app bundle");
            }
            Ok(bundle)
        })
        .await?
    }
    .await;
    let _ = fs::remove_file(&download);
    let _ = fs::remove_dir_all(&stage);
    result
}

#[cfg(target_os = "macos")]
fn find_app_bundle(dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && path.extension().and_then(|e| e.to_str()) == Some("app") {
            return Some(path);
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn parent_sibling(bundle: &Path, tag: &str) -> PathBuf {
    let name = bundle.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Other Place.app".into());
    bundle.with_file_name(format!(".{name}{tag}"))
}

async fn fetch(
    asset: &Asset,
    token: Option<&str>,
    to: &Path,
    progress: &futures::channel::mpsc::UnboundedSender<String>,
) -> Result<()> {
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
    let mut last_report = Instant::now() - Duration::from_secs(1);
    let mut body = response.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk?;
        hash.update(&chunk);
        len += chunk.len() as u64;
        file.write_all(&chunk)?;
        if last_report.elapsed() >= Duration::from_millis(120) || len == asset.size {
            last_report = Instant::now();
            let pct = if asset.size > 0 { (len * 100 / asset.size).min(100) } else { 0 };
            let _ = progress.unbounded_send(format!(
                "Downloading {:.1} / {:.1} MB ({pct}%)…",
                len as f64 / 1_048_576.0,
                asset.size as f64 / 1_048_576.0,
            ));
        }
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
fn unpack(download: &Path, new: &Path, exe: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(fs::File::open(download)?));
    let mut found_bin = false;
    let dir = exe.parent();
    for entry in archive.entries()? {
        let mut entry = entry?;
        let rel = entry.path()?.into_owned();
        if rel == Path::new("other-place/other-place") {
            let mut out = fs::File::create(new)?;
            std::io::copy(&mut entry, &mut out)?;
            out.sync_all()?;
            fs::set_permissions(new, fs::Permissions::from_mode(0o755))?;
            found_bin = true;
        } else if let Some(dir) = dir {
            // Refresh bundled helper scripts/icon in managed install directories.
            let managed_dir = dir.join("other-place.png").exists();
            for extra in ["other-place.png", "uninstall.sh", "linux-update.sh"] {
                if rel == Path::new("other-place").join(extra) {
                    let dest = dir.join(extra);
                    if managed_dir || dest.exists() {
                        let tmp = dir.join(format!(".{extra}.new"));
                        if let Ok(mut out) = fs::File::create(&tmp)
                            && std::io::copy(&mut entry, &mut out).is_ok()
                        {
                            let _ = out.sync_all();
                            if extra.ends_with(".sh") {
                                let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755));
                            }
                            let _ = fs::rename(&tmp, &dest);
                        }
                    }
                }
            }
        }
    }
    ensure!(found_bin, "the download has no program in it");
    Ok(())
}

#[cfg(all(not(target_os = "linux"), not(target_os = "macos")))]
fn unpack(download: &Path, new: &Path, _exe: &Path) -> Result<()> {
    fs::rename(download, new)?;
    Ok(())
}

fn verify(new: &Path, target: &UpdateTarget) -> Result<()> {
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
    match target {
        UpdateTarget::Build { latest } => {
            ensure!(
                out.starts_with("Other Place ") && out.ends_with(&format!("(build {latest})")),
                "the download isn't build {latest}"
            );
        }
        UpdateTarget::Release { latest } => {
            ensure!(
                out == format!("Other Place {latest}") || out.starts_with(&format!("Other Place {latest} ")),
                "the download isn't version {latest}"
            );
        }
    }
    Ok(())
}

#[cfg(all(not(windows), not(target_os = "macos")))]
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

fn clean_up(target: &InstallTarget) {
    #[cfg(target_os = "macos")]
    {
        let InstallTarget::AppBundle { bundle } = target;
        let backup = parent_sibling(bundle, ".old");
        if backup.exists() {
            let _ = fs::remove_dir_all(backup);
        }
        if let (Some(parent), Some(name)) = (bundle.parent(), bundle.file_name()) {
            let name = name.to_string_lossy();
            let _ = fs::remove_file(parent.join(format!(".{name}.download.zip")));
            let _ = fs::remove_dir_all(parent.join(format!(".{name}.stage")));
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let InstallTarget::Exe(exe) = target;
        let suffix = std::env::consts::EXE_SUFFIX;
        for path in [sibling(exe, ".old", suffix), sibling(exe, ".new", suffix), sibling(exe, ".download", "")] {
            if path.exists() {
                let _ = fs::remove_file(path);
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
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
    use std::path::Path;

    use super::{app_bundle_for, build_of, parse};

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

    #[test]
    fn finds_macos_app_bundle() {
        assert_eq!(
            app_bundle_for(Path::new("/Applications/Other Place.app/Contents/MacOS/other-place")),
            Some(Path::new("/Applications/Other Place.app").to_path_buf())
        );
        assert_eq!(app_bundle_for(Path::new("/Users/me/target/debug/other-place")), None);
    }
}
