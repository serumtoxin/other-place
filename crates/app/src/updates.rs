use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail, ensure};
use futures::StreamExt as _;
use gpui::{App, AsyncApp};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use crate::notify::Notifier;
use crate::runtime;
use crate::state::AppState;

const API: &str = "https://api.github.com/repos/serumtoxin/other-place";
const CHECK_EVERY: Duration = Duration::from_secs(60 * 60);
const RETRY_FIRST: Duration = Duration::from_secs(2 * 60);
const TICK: Duration = Duration::from_secs(30);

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

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Release {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    html_url: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Asset {
    name: String,
    url: String,
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Channel {
    Release,
    Build,
}

impl Channel {
    fn current() -> Self {
        if build().is_some() { Self::Build } else { Self::Release }
    }

    fn url(self) -> String {
        match self {
            Self::Release => format!("{API}/releases/latest"),
            Self::Build => format!("{API}/releases/tags/dev"),
        }
    }
}

#[derive(Clone, Debug)]
struct Schedule {
    last_attempt: Option<SystemTime>,
    wait: Duration,
    failures: u32,
}

impl Schedule {
    fn new() -> Self {
        Self { last_attempt: None, wait: Duration::ZERO, failures: 0 }
    }

    fn due(&mut self, now: SystemTime) -> bool {
        let Some(last) = self.last_attempt else {
            return true;
        };
        if now < last {
            self.last_attempt = Some(now);
            return false;
        }
        now.duration_since(last).unwrap_or_default() >= self.wait
    }

    fn succeed(&mut self, now: SystemTime) {
        self.failures = 0;
        self.last_attempt = Some(now);
        self.wait = CHECK_EVERY;
    }

    fn fail(&mut self, now: SystemTime) {
        self.failures = self.failures.saturating_add(1);
        let factor = 1u32 << self.failures.saturating_sub(1).min(16);
        self.wait = RETRY_FIRST.saturating_mul(factor).min(CHECK_EVERY);
        self.last_attempt = Some(now);
    }

    fn rate_limited(&mut self, now: SystemTime, wait: Option<Duration>) {
        match wait.filter(|wait| !wait.is_zero()) {
            Some(wait) => {
                self.last_attempt = Some(now);
                self.wait = wait;
            }
            None => self.fail(now),
        }
    }
}

#[derive(Debug, PartialEq)]
struct Reply {
    status: u16,
    etag: Option<String>,
    retry_after: Option<String>,
    ratelimit_reset: Option<String>,
    body: Vec<u8>,
}

#[derive(Debug, PartialEq)]
enum Answer {
    Release { etag: Option<String>, release: Release },
    NotModified { etag: Option<String> },
    RateLimited { wait: Option<Duration> },
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CheckFailure {
    RateLimited { wait: Option<Duration> },
    Failed,
}

fn rate_limit_wait(now: SystemTime, retry_after: Option<&str>, reset: Option<&str>) -> Option<Duration> {
    if let Some(raw) = retry_after.map(str::trim) {
        if let Ok(secs) = raw.parse::<u64>() {
            let wait = Duration::from_secs(secs);
            if !wait.is_zero() {
                return Some(wait);
            }
        } else if let Ok(date) = chrono::DateTime::parse_from_rfc2822(raw) {
            let secs = date.timestamp();
            if secs >= 0 {
                let at = UNIX_EPOCH + Duration::from_secs(secs as u64);
                if let Ok(wait) = at.duration_since(now)
                    && !wait.is_zero()
                {
                    return Some(wait);
                }
            }
        }
    }
    let secs = reset?.trim().parse::<u64>().ok()?;
    let at = UNIX_EPOCH + Duration::from_secs(secs);
    at.duration_since(now).ok().filter(|wait| !wait.is_zero())
}

fn interpret_reply(reply: Reply, now: SystemTime) -> Answer {
    match reply.status {
        200 => match serde_json::from_slice::<Release>(&reply.body) {
            Ok(release) => Answer::Release { etag: reply.etag, release },
            Err(_) => Answer::Failed,
        },
        304 => Answer::NotModified { etag: reply.etag },
        403 | 429 => Answer::RateLimited {
            wait: rate_limit_wait(now, reply.retry_after.as_deref(), reply.ratelimit_reset.as_deref()),
        },
        _ => Answer::Failed,
    }
}

#[derive(Debug)]
struct ChannelState {
    schedule: Schedule,
    etag: Option<String>,
    cached: Option<Release>,
}

impl ChannelState {
    fn new() -> Self {
        Self { schedule: Schedule::new(), etag: None, cached: None }
    }

    fn if_none_match(&self) -> Option<String> {
        self.etag.clone()
    }

    fn accept(&mut self, answer: Answer, now: SystemTime) -> Result<Release, CheckFailure> {
        match answer {
            Answer::Release { etag, release } => {
                self.etag = etag;
                self.cached = Some(release.clone());
                self.schedule.succeed(now);
                Ok(release)
            }
            Answer::NotModified { etag } => {
                if etag.is_some() {
                    self.etag = etag;
                }
                match self.cached.clone() {
                    Some(release) => {
                        self.schedule.succeed(now);
                        Ok(release)
                    }
                    None => {
                        self.reject(now);
                        Err(CheckFailure::Failed)
                    }
                }
            }
            Answer::RateLimited { wait } => {
                self.schedule.rate_limited(now, wait);
                Err(CheckFailure::RateLimited { wait })
            }
            Answer::Failed => {
                self.schedule.fail(now);
                Err(CheckFailure::Failed)
            }
        }
    }

    fn reject(&mut self, now: SystemTime) {
        self.etag = None;
        self.cached = None;
        self.schedule.fail(now);
    }
}

struct Channels {
    release: ChannelState,
    build: ChannelState,
}

impl Channels {
    fn new() -> Self {
        Self { release: ChannelState::new(), build: ChannelState::new() }
    }

    fn get(&mut self, channel: Channel) -> &mut ChannelState {
        match channel {
            Channel::Release => &mut self.release,
            Channel::Build => &mut self.build,
        }
    }
}

enum Availability {
    Newer { key: String, update: AvailableUpdate },
    UpToDate,
    Unrecognized,
}

enum Request {
    CheckNow,
    WindowActive,
}

static SENDER: Mutex<Option<futures::channel::mpsc::UnboundedSender<Request>>> = Mutex::new(None);

fn send(command: Request) {
    if let Some(tx) = SENDER.lock().unwrap().as_ref() {
        let _ = tx.unbounded_send(command);
    }
}

fn current_time() -> SystemTime {
    SystemTime::now()
}

/// Wake the update loop when the main window becomes active again.
pub fn window_active() {
    send(Request::WindowActive);
}

pub fn init(cx: &mut App) {
    if let Some(target) = current_install_target() {
        clean_up(&target);
    }
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    *SENDER.lock().unwrap() = Some(tx);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut channels = Channels::new();
        let mut told: Option<String> = None;
        let mut request = Some(Request::WindowActive);
        loop {
            match request {
                Some(Request::CheckNow) => run_check(cx, &mut channels, &mut told, Trigger::Manual).await,
                Some(Request::WindowActive) | None => {
                    if auto_due(cx, &mut channels) {
                        run_check(cx, &mut channels, &mut told, Trigger::Auto).await;
                    }
                }
            }
            request = {
                let timer = cx.background_executor().timer(TICK);
                futures::pin_mut!(timer);
                let next = rx.next();
                futures::pin_mut!(next);
                match futures::future::select(timer, next).await {
                    futures::future::Either::Left(_) => None,
                    futures::future::Either::Right((Some(request), _)) => Some(request),
                    futures::future::Either::Right((None, _)) => break,
                }
            };
        }
    })
    .detach();
}

fn auto_due(cx: &mut AsyncApp, channels: &mut Channels) -> bool {
    let on = cx.update(|cx| AppState::global(cx).read(cx).settings.notifications.check_updates);
    if !on {
        return false;
    }
    let now = current_time();
    channels.get(Channel::current()).schedule.due(now)
}

/// Manually check for updates from Settings, always giving feedback.
pub fn check_now(_cx: &mut App) {
    send(Request::CheckNow);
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Trigger {
    Auto,
    Manual,
}

async fn run_check(cx: &mut AsyncApp, channels: &mut Channels, told: &mut Option<String>, trigger: Trigger) {
    let channel = Channel::current();
    if trigger == Trigger::Auto {
        let on = cx.update(|cx| AppState::global(cx).read(cx).settings.notifications.check_updates);
        if !on {
            return;
        }
    }
    let token = match channel {
        Channel::Build => cx.background_executor().spawn(async { github_token() }).await,
        Channel::Release => None,
    };
    let url = channel.url();
    let etag = channels.get(channel).if_none_match();
    let reply = runtime::spawn(fetch_reply(url, etag, token.clone())).await;
    let now = current_time();
    let answer = match reply {
        Some(reply) => interpret_reply(reply, now),
        None => Answer::Failed,
    };
    let outcome = {
        let state = channels.get(channel);
        state.accept(answer, now).and_then(|release| match assess(channel, &release, token) {
            Availability::UpToDate => {
                if trigger == Trigger::Manual {
                    let current = version_line();
                    let _ = cx.update(|cx| {
                        Notifier::global(cx).update(cx, |n, cx| {
                            n.app_notice("You're up to date".into(), format!("{current} is the latest available."), None, cx);
                        });
                    });
                }
                Ok(())
            }
            Availability::Newer { key, update } => {
                if trigger == Trigger::Auto && told.as_deref() == Some(key.as_str()) {
                    return Ok(());
                }
                let shown = cx
                    .update(|cx| Notifier::global(cx).update(cx, |n, cx| n.update_available(update, cx)));
                if shown {
                    *told = Some(key);
                }
                Ok(())
            }
            Availability::Unrecognized => {
                channels.get(channel).reject(now);
                Err(CheckFailure::Failed)
            }
        })
    };
    if let Err(failure) = outcome
        && trigger == Trigger::Manual
    {
        let (title, body) = match failure {
            CheckFailure::RateLimited { wait: Some(wait) } => (
                "Couldn't check for updates".into(),
                format!("GitHub asked to slow down. Try again in {}.", wait_label(wait)),
            ),
            _ => (
                "Couldn't check for updates".into(),
                "GitHub didn't answer. Check your connection and try again.".into(),
            ),
        };
        let _ = cx.update(|cx| {
            Notifier::global(cx).update(cx, |n, cx| n.app_notice(title, body, None, cx));
        });
    }
}

fn wait_label(wait: Duration) -> String {
    let secs = wait.as_secs().max(1);
    if secs >= 3600 {
        format!("{} h", secs.div_ceil(3600))
    } else {
        format!("{} min", secs.div_ceil(60))
    }
}

fn assess(channel: Channel, release: &Release, token: Option<String>) -> Availability {
    let asset = ASSET.and_then(|name| release.assets.iter().find(|a| a.name == name)).cloned();
    match channel {
        Channel::Release => {
            let current = env!("CARGO_PKG_VERSION");
            let Some(version) = parse(&release.tag_name) else {
                log::warn!("update check: release tag {} is not a version", release.tag_name);
                return Availability::Unrecognized;
            };
            if Some(version) <= parse(current) {
                return Availability::UpToDate;
            }
            let version = release.tag_name.trim_start_matches('v').to_string();
            let update = AvailableUpdate {
                target: UpdateTarget::Release { latest: version.clone() },
                label: version,
                current_label: current.to_string(),
                html_url: release.html_url.clone(),
                asset,
                token: None,
                install_target: current_install_target(),
            };
            Availability::Newer { key: release.tag_name.clone(), update }
        }
        Channel::Build => {
            let Some(mine) = build() else {
                return Availability::Unrecognized;
            };
            let Some(latest) = release.name.as_deref().and_then(build_of) else {
                log::warn!("update check: the dev release has no build number");
                return Availability::Unrecognized;
            };
            if latest <= mine {
                return Availability::UpToDate;
            }
            let update = AvailableUpdate {
                target: UpdateTarget::Build { latest },
                label: format!("build {latest}"),
                current_label: format!("build {mine}"),
                html_url: release.html_url.clone(),
                asset,
                token,
                install_target: current_install_target(),
            };
            Availability::Newer { key: latest.to_string(), update }
        }
    }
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

async fn fetch_reply(url: String, etag: Option<String>, token: Option<String>) -> Option<Reply> {
    let mut request = runtime::http().get(url).header("Accept", "application/vnd.github+json");
    if let Some(etag) = etag {
        request = request.header("If-None-Match", etag);
    }
    if let Some(token) = &token {
        request = request.bearer_auth(token);
    }
    let response = match request.send().await {
        Ok(response) => response,
        Err(e) => {
            log::debug!("update check: request failed: {e}");
            return None;
        }
    };
    let status = response.status();
    if status != reqwest::StatusCode::OK && status != reqwest::StatusCode::NOT_MODIFIED {
        log::debug!("update check: HTTP {status}");
    }
    let etag = header(&response, reqwest::header::ETAG);
    let retry_after = header(&response, reqwest::header::RETRY_AFTER);
    let ratelimit_reset = header(&response, reqwest::header::HeaderName::from_static("x-ratelimit-reset"));
    let body = if status == reqwest::StatusCode::OK {
        match response.bytes().await {
            Ok(body) => body.to_vec(),
            Err(e) => {
                log::debug!("update check: response failed: {e}");
                return None;
            }
        }
    } else {
        Vec::new()
    };
    Some(Reply { status: status.as_u16(), etag, retry_after, ratelimit_reset, body })
}

fn header(response: &reqwest::Response, name: reqwest::header::HeaderName) -> Option<String> {
    response.headers().get(name).and_then(|value| value.to_str().ok()).map(str::to_string)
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
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::{
        Answer, Channel, ChannelState, Channels, CHECK_EVERY, CheckFailure, Reply, RETRY_FIRST, Schedule, app_bundle_for, build_of,
        interpret_reply, parse, rate_limit_wait,
    };

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn reply(status: u16, etag: Option<&str>, body: &str) -> Reply {
        Reply {
            status,
            etag: etag.map(str::to_string),
            retry_after: None,
            ratelimit_reset: None,
            body: body.as_bytes().to_vec(),
        }
    }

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

    #[test]
    fn first_check_is_due() {
        assert!(Schedule::new().due(at(100)));
    }

    #[test]
    fn not_due_until_the_interval_passes() {
        let mut schedule = Schedule::new();
        schedule.succeed(at(1_000));
        assert!(!schedule.due(at(1_000)));
        assert!(!schedule.due(at(1_000 + CHECK_EVERY.as_secs() - 1)));
        assert!(schedule.due(at(1_000 + CHECK_EVERY.as_secs())));
    }

    #[test]
    fn woke_after_long_sleep_checks_once_then_waits() {
        let mut schedule = Schedule::new();
        schedule.succeed(at(1_000));
        let woke = at(1_000 + 8 * 3_600);
        assert!(schedule.due(woke));
        schedule.succeed(woke);
        assert!(!schedule.due(at(1_000 + 8 * 3_600 + 1)));
        assert!(schedule.due(at(1_000 + 8 * 3_600 + CHECK_EVERY.as_secs())));
    }

    #[test]
    fn clock_moved_backwards_rebases_without_stalling() {
        let mut schedule = Schedule::new();
        schedule.succeed(at(10_000));
        let back = 10_000 - 3_600;
        assert!(!schedule.due(at(back)));
        assert!(!schedule.due(at(back + CHECK_EVERY.as_secs() - 1)));
        assert!(schedule.due(at(back + CHECK_EVERY.as_secs())));
    }

    #[test]
    fn failure_backoff_grows_up_to_the_normal_interval() {
        let mut schedule = Schedule::new();
        let mut now = 1_000;
        let mut waits = Vec::new();
        for _ in 0..7 {
            schedule.fail(at(now));
            waits.push(schedule.wait);
            now += schedule.wait.as_secs();
        }
        assert_eq!(
            waits,
            vec![
                Duration::from_secs(120),
                Duration::from_secs(240),
                Duration::from_secs(480),
                Duration::from_secs(960),
                Duration::from_secs(1_920),
                CHECK_EVERY,
                CHECK_EVERY,
            ]
        );
        let mut schedule = Schedule::new();
        schedule.fail(at(1_000));
        assert!(!schedule.due(at(1_000 + RETRY_FIRST.as_secs() - 1)));
        assert!(schedule.due(at(1_000 + RETRY_FIRST.as_secs())));
        schedule.fail(at(2_000));
        schedule.succeed(at(3_000));
        schedule.fail(at(4_000));
        assert_eq!(schedule.wait, RETRY_FIRST);
    }

    #[test]
    fn rate_limit_respects_retry_after_and_reset() {
        let mut schedule = Schedule::new();
        schedule.rate_limited(at(1_000), Some(Duration::from_secs(600)));
        assert!(!schedule.due(at(1_599)));
        assert!(schedule.due(at(1_600)));

        let mut schedule = Schedule::new();
        schedule.rate_limited(at(1_000), Some(Duration::from_secs(2 * 3_600)));
        assert!(!schedule.due(at(1_000 + 3_600)));
        assert!(schedule.due(at(1_000 + 2 * 3_600)));

        let mut schedule = Schedule::new();
        schedule.rate_limited(at(1_000), None);
        assert_eq!(schedule.wait, RETRY_FIRST);
    }

    #[test]
    fn rate_limit_headers_choose_retry_after_or_reset() {
        let now = at(1_445_412_480);
        assert_eq!(rate_limit_wait(now, Some("120"), None), Some(Duration::from_secs(120)));
        assert_eq!(rate_limit_wait(now, Some("Wed, 21 Oct 2015 07:30:00 GMT"), None), Some(Duration::from_secs(120)));
        assert_eq!(rate_limit_wait(now, None, Some("1445412600")), Some(Duration::from_secs(120)));
        assert_eq!(
            rate_limit_wait(now, Some("Wed, 21 Oct 2015 07:30:00 GMT"), Some("1445413000")),
            Some(Duration::from_secs(120))
        );
        assert_eq!(rate_limit_wait(now, None, Some("1445412480")), None);
    }

    #[test]
    fn answer_200_stores_etag_and_release() {
        let body = r#"{"tag_name":"v9.9.9","html_url":"https://example.test","assets":[]}"#;
        let outcome = interpret_reply(reply(200, Some("\"etag-1\""), body), at(1_000));
        match &outcome {
            Answer::Release { etag, release } => {
                assert_eq!(etag.as_deref(), Some("\"etag-1\""));
                assert_eq!(release.tag_name, "v9.9.9");
                assert_eq!(parse(&release.tag_name), Some((9, 9, 9)));
            }
            other => panic!("expected release, got {other:?}"),
        }
        let mut state = ChannelState::new();
        let got = state.accept(outcome, at(1_000)).unwrap();
        assert_eq!(got.tag_name, "v9.9.9");
        assert_eq!(state.if_none_match().as_deref(), Some("\"etag-1\""));
        assert!(!state.schedule.due(at(1_000 + CHECK_EVERY.as_secs() - 1)));
        assert!(state.schedule.due(at(1_000 + CHECK_EVERY.as_secs())));
    }

    #[test]
    fn answer_304_reuses_cached_release() {
        let body = r#"{"tag_name":"v9.9.9","html_url":"https://example.test","assets":[]}"#;
        let mut state = ChannelState::new();
        state
            .accept(interpret_reply(reply(200, Some("\"etag-1\""), body), at(1_000)), at(1_000))
            .unwrap();
        let not_modified = interpret_reply(reply(304, Some("\"etag-1\""), ""), at(2_000));
        assert_eq!(not_modified, Answer::NotModified { etag: Some("\"etag-1\"".into()) });
        let got = state.accept(not_modified, at(2_000)).unwrap();
        assert_eq!(got.tag_name, "v9.9.9");
        assert_eq!(state.if_none_match().as_deref(), Some("\"etag-1\""));
        assert_eq!(state.cached.as_ref().map(|r| r.tag_name.as_str()), Some("v9.9.9"));
        assert!(!state.schedule.due(at(2_000 + CHECK_EVERY.as_secs() - 1)));
        assert!(state.schedule.due(at(2_000 + CHECK_EVERY.as_secs())));

        let mut empty = ChannelState::new();
        assert_eq!(empty.accept(Answer::NotModified { etag: None }, at(0)), Err(CheckFailure::Failed));
        assert_eq!(empty.if_none_match(), None);
        assert_eq!(empty.schedule.wait, RETRY_FIRST);
    }

    #[test]
    fn failed_answer_backs_off_and_rate_limit_waits() {
        let outcome = interpret_reply(reply(500, Some("\"etag\""), "boom"), at(1_000));
        assert_eq!(outcome, Answer::Failed);
        let mut state = ChannelState::new();
        assert_eq!(state.accept(outcome, at(1_000)), Err(CheckFailure::Failed));
        assert_eq!(state.schedule.wait, RETRY_FIRST);
        assert!(!state.schedule.due(at(1_000 + RETRY_FIRST.as_secs() - 1)));
        assert!(state.schedule.due(at(1_000 + RETRY_FIRST.as_secs())));

        let bad_json = interpret_reply(reply(200, Some("\"etag\""), "not json"), at(1_000));
        assert_eq!(bad_json, Answer::Failed);

        let limited = interpret_reply(reply(429, None, ""), at(9_000_000));
        assert_eq!(limited, Answer::RateLimited { wait: None });

        let mut r = reply(403, None, "");
        r.retry_after = Some("300".into());
        assert_eq!(interpret_reply(r, at(1_000)), Answer::RateLimited { wait: Some(Duration::from_secs(300)) });

        let mut r = reply(403, None, "");
        r.ratelimit_reset = Some("4600".into());
        assert_eq!(interpret_reply(r, at(1_000)), Answer::RateLimited { wait: Some(Duration::from_secs(3_600)) });
    }

    #[test]
    fn etag_does_not_hide_an_unshown_update() {
        let body = r#"{"tag_name":"v9.9.9","html_url":"https://example.test","assets":[]}"#;
        let mut state = ChannelState::new();
        let first = state
            .accept(interpret_reply(reply(200, Some("\"etag-1\""), body), at(1_000)), at(1_000))
            .unwrap();
        assert_eq!(parse(&first.tag_name), Some((9, 9, 9)));
        let second = state
            .accept(interpret_reply(reply(304, Some("\"etag-1\""), ""), at(2_000)), at(2_000))
            .unwrap();
        assert_eq!(parse(&second.tag_name), Some((9, 9, 9)));
    }

    #[test]
    fn release_and_build_channels_keep_separate_etags() {
        let mut channels = Channels::new();
        let release_body = r#"{"tag_name":"v9.9.9","html_url":"https://example.test","assets":[]}"#;
        let build_body = r#"{"tag_name":"dev","name":"Build 99","html_url":"https://example.test","assets":[]}"#;
        channels
            .get(Channel::Release)
            .accept(interpret_reply(reply(200, Some("\"rel\""), release_body), at(1_000)), at(1_000))
            .unwrap();
        channels
            .get(Channel::Build)
            .accept(interpret_reply(reply(200, Some("\"dev\""), build_body), at(2_000)), at(2_000))
            .unwrap();
        assert_eq!(channels.get(Channel::Release).if_none_match().as_deref(), Some("\"rel\""));
        assert_eq!(channels.get(Channel::Build).if_none_match().as_deref(), Some("\"dev\""));
        assert_eq!(Channel::Release.url(), "https://api.github.com/repos/serumtoxin/other-place/releases/latest");
        assert_eq!(Channel::Build.url(), "https://api.github.com/repos/serumtoxin/other-place/releases/tags/dev");
    }
}
