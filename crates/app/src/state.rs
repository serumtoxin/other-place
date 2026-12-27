use std::collections::HashMap;
use std::time::Duration;

use gpui::{App, AppContext, AsyncApp, Context, Entity, EventEmitter, Global, Task, WeakEntity};
use twitch::helix::{self, DeviceCode, FollowedChannel, Helix, Stream, Token, User};

use crate::runtime;
use crate::secrets;
use crate::settings::Settings;
use crate::storage;
use crate::userdata::{History, HistoryEntry, HistoryKind, UserMarks};

const SETTINGS_FILE: &str = "settings.json";
const MARKS_FILE: &str = "users.json";
const HISTORY_FILE: &str = "history.json";
pub fn builtin_client_id() -> Option<&'static str> {
    option_env!("OTHER_PLACE_CLIENT_ID").map(str::trim).filter(|s| !s.is_empty())
}

#[derive(Clone, Debug, PartialEq)]
pub enum LoginState {
    LoggedOut,
    Validating,
    AwaitingCode(DeviceCode),
    LoggedIn,
    Error(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum StateEvent {
    SettingsChanged,
    AuthChanged,
    MarksChanged,
}

pub struct AppState {
    pub settings: Settings,
    pub marks: UserMarks,
    pub history: History,
    pub login: LoginState,
    pub token: Option<Token>,
    pub helix: Option<Helix>,
    pub me: Option<User>,
    pub follows: Vec<FollowedChannel>,
    pub users: HashMap<String, User>,
    pub live: Vec<Stream>,
    pub popular: Vec<twitch::gql::StreamCard>,
    pub top_games: Vec<twitch::gql::Game>,
    pub popular_loading: bool,
    pub popular_error: bool,
    pub follows_loading: bool,
    pub system_appearance: gpui::WindowAppearance,
    follows_retry: u32,
    pub feed_trouble: Option<FeedTrouble>,
    follows_retry_task: Option<Task<()>>,
    save_task: Option<Task<()>>,
    login_task: Option<Task<()>>,
    keep_login: Option<Task<()>>,
    renewed_at: Option<std::time::Instant>,
    renewal: Option<LoginCheck>,
    background: bool,
    _refresh_task: Task<()>,
}

type LoginCheck = futures::future::Shared<futures::future::LocalBoxFuture<'static, Result<Token, String>>>;

fn is_offline(error: &anyhow::Error) -> bool {
    error.chain().any(|e| e.downcast_ref::<reqwest::Error>().is_some_and(|e| e.is_connect() || e.is_timeout()))
}

#[derive(Clone, PartialEq)]
pub enum FeedTrouble {
    Renewing,
    Waiting { reason: String, at: std::time::Instant },
    Retrying { reason: String },
}

impl EventEmitter<StateEvent> for AppState {}

struct GlobalAppState(Entity<AppState>);
impl Global for GlobalAppState {}

impl AppState {
    pub fn init(cx: &mut App) -> Entity<AppState> {
        let state = cx.new(|cx| {
            let refresh = cx.spawn(async move |this: WeakEntity<AppState>, cx: &mut AsyncApp| loop {
                cx.background_executor().timer(Duration::from_secs(120)).await;
                if this.update(cx, |this, cx| {
                    if !this.background {
                        this.refresh_live(cx);
                        this.refresh_popular(cx);
                    }
                })
                .is_err()
                {
                    break;
                }
            });
            let mut settings: Settings = storage::load(SETTINGS_FILE);
            if !crate::themes::THEMES.iter().any(|t| t.id == settings.appearance.theme) {
                settings.appearance.theme = "ink".into();
            }
            if settings.player.web_token.is_empty() {
                settings.player.web_token = secrets::get(secrets::WEB_TOKEN).unwrap_or_default();
            } else {
                secrets::set(secrets::WEB_TOKEN, &settings.player.web_token);
                storage::save(SETTINGS_FILE, &settings);
            }
            if settings.chat.max_messages == 1000 {
                settings.chat.max_messages = 250;
            }
            crate::sound::sync_tv(&settings.player);
            let mut state = AppState {
                settings,
                marks: storage::load(MARKS_FILE),
                history: storage::load(HISTORY_FILE),
                login: LoginState::LoggedOut,
                token: None,
                helix: None,
                me: None,
                follows: Vec::new(),
                users: HashMap::new(),
                live: Vec::new(),
                popular: Vec::new(),
                top_games: Vec::new(),
                popular_loading: false,
                popular_error: false,
                follows_loading: false,
                system_appearance: gpui::WindowAppearance::Light,
                follows_retry: 0,
                feed_trouble: None,
                follows_retry_task: None,
                save_task: None,
                login_task: None,
                keep_login: None,
                renewed_at: None,
                renewal: None,
                background: false,
                _refresh_task: refresh,
            };
            state.refresh_popular(cx);
            let saved: Option<Token> = secrets::get(secrets::LOGIN);
            if let Some(token) = saved {
                crate::logging::set_identity(&[&token.login, &token.user_id]);
                state.validate_saved_token(token, cx);
            }
            state
        });
        cx.set_global(GlobalAppState(state.clone()));
        state
    }

    pub fn global(cx: &App) -> Entity<AppState> {
        cx.global::<GlobalAppState>().0.clone()
    }

    pub fn playback_auth(&self) -> Vec<player::access::PlaybackAuth> {
        let mut out = Vec::new();
        let web = self.settings.player.web_token.trim();
        if !web.is_empty() {
            out.push(player::access::PlaybackAuth {
                client_id: player::access::WEB_CLIENT_ID.to_string(),
                token: web.to_string(),
            });
        }
        out
    }

    pub fn client_id(&self) -> String {
        builtin_client_id().unwrap_or_default().to_string()
    }

    pub fn is_logged_in(&self) -> bool {
        self.helix.is_some()
    }

    pub fn my_login(&self) -> Option<&str> {
        self.token.as_ref().map(|t| t.login.as_str())
    }

    pub fn set_background(&mut self, background: bool, cx: &mut Context<Self>) {
        if self.background == background {
            return;
        }
        self.background = background;
        crate::images::set_background(background, cx);
        if !background {
            self.refresh_live(cx);
            self.refresh_popular(cx);
        }
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.save_task = Some(cx.spawn(async move |this: WeakEntity<AppState>, cx: &mut AsyncApp| {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let Ok((settings, marks, history)) = this.read_with(cx, |this, _| {
                (this.settings.clone(), this.marks.clone(), this.history.clone())
            }) else {
                return;
            };
            cx.background_executor()
                .spawn(async move {
                    storage::save(SETTINGS_FILE, &settings);
                    match settings.player.web_token.trim() {
                        "" => secrets::remove(secrets::WEB_TOKEN),
                        token => secrets::set(secrets::WEB_TOKEN, &token),
                    }
                    storage::save(MARKS_FILE, &marks);
                    storage::save(HISTORY_FILE, &history);
                })
                .await;
        }));
    }

    pub fn update_settings(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Settings)) {
        let before = self.settings.clone();
        f(&mut self.settings);
        crate::sound::sync_tv(&self.settings.player);
        if before.appearance != self.settings.appearance {
            self.apply_color_mode(cx);
        }
        if before != self.settings {
            self.schedule_save(cx);
            cx.emit(StateEvent::SettingsChanged);
            cx.notify();
        }
    }

    pub fn update_mark(
        &mut self,
        user_id: &str,
        login: &str,
        display_name: &str,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut crate::userdata::UserMark),
    ) {
        self.marks.update(user_id, login, display_name, f);
        self.schedule_save(cx);
        cx.emit(StateEvent::MarksChanged);
        cx.notify();
    }

    pub fn apply_color_mode(&mut self, cx: &mut Context<Self>) {
        let mode = self.settings.appearance.mode();
        let scheme = mode.resolve(self.system_appearance);
        let before = (crate::theme::scheme_id(), crate::theme::scheme());
        crate::theme::set_theme(&self.settings.appearance.theme, scheme);
        if before != (crate::theme::scheme_id(), crate::theme::scheme()) {
            cx.refresh_windows();
            crate::mac::set_dock_icon(crate::app_icon::dock_png());
        }
    }

    pub fn set_system_appearance(&mut self, appearance: gpui::WindowAppearance, cx: &mut Context<Self>) {
        self.system_appearance = appearance;
        self.apply_color_mode(cx);
    }

    pub fn remove_mark(&mut self, key: &str, cx: &mut Context<Self>) {
        self.marks.users.remove(key);
        self.schedule_save(cx);
        cx.emit(StateEvent::MarksChanged);
        cx.notify();
    }

    pub fn record_history(&mut self, entry: HistoryEntry, cx: &mut Context<Self>) {
        self.history.record(entry);
        self.schedule_save(cx);
        cx.notify();
    }

    pub fn update_history_position(
        &mut self,
        kind: HistoryKind,
        id: &str,
        position: f64,
        duration: Option<f64>,
        cx: &mut Context<Self>,
    ) {
        self.history.update_position(kind, id, position, duration);
        self.schedule_save(cx);
    }

    pub fn remove_history(&mut self, kind: HistoryKind, id: &str, cx: &mut Context<Self>) {
        self.history.remove(kind, id);
        self.schedule_save(cx);
        cx.notify();
    }

    pub fn set_watched_until(&mut self, vod_id: &str, at: Option<f64>, cx: &mut Context<Self>) {
        if let Some(e) = self.history.entries.iter_mut().find(|e| e.kind == HistoryKind::Vod && e.id == vod_id) {
            e.watched_until = at;
            self.schedule_save(cx);
            cx.notify();
        }
    }

    pub fn add_vod_bookmark(&mut self, b: crate::userdata::VodBookmark, cx: &mut Context<Self>) {
        self.history.vod_bookmarks.insert(0, b);
        self.schedule_save(cx);
        cx.notify();
    }

    pub fn remove_vod_bookmark(&mut self, id: i64, cx: &mut Context<Self>) {
        self.history.vod_bookmarks.retain(|b| b.id != id);
        self.schedule_save(cx);
        cx.notify();
    }

    pub fn is_favorite_emote(&self, e: &twitch::emotes::Emote) -> bool {
        self.settings.chat.favorite_emotes.iter().any(|f| f.provider == e.provider && f.id == e.id)
    }

    pub fn toggle_favorite_emote(&mut self, e: &twitch::emotes::Emote, cx: &mut Context<Self>) {
        let e = e.clone();
        self.update_settings(cx, |s| {
            let favs = &mut s.chat.favorite_emotes;
            match favs.iter().position(|f| f.provider == e.provider && f.id == e.id) {
                Some(i) => {
                    favs.remove(i);
                }
                None => favs.push(e),
            }
        });
    }

    pub fn is_snippet(&self, id: &str) -> bool {
        !id.is_empty() && self.history.snippets.iter().any(|b| b.id == id)
    }

    pub fn toggle_snippet(&mut self, snippet: crate::userdata::Snippet, cx: &mut Context<Self>) {
        if let Some(i) = self.history.snippets.iter().position(|b| b.id == snippet.id) {
            self.history.snippets.remove(i);
        } else {
            self.history.snippets.insert(0, snippet);
        }
        self.schedule_save(cx);
        cx.notify();
    }

    pub fn remove_snippet(&mut self, id: &str, cx: &mut Context<Self>) {
        self.history.snippets.retain(|b| b.id != id);
        self.schedule_save(cx);
        cx.notify();
    }

    pub fn clear_history(&mut self, kind: HistoryKind, cx: &mut Context<Self>) {
        self.history.clear(kind);
        self.schedule_save(cx);
        cx.notify();
    }

    fn validate_saved_token(&mut self, token: Token, cx: &mut Context<Self>) {
        self.login = LoginState::Validating;
        let retry = token.clone();
        self.login_task = Some(cx.spawn(async move |this: WeakEntity<AppState>, cx: &mut AsyncApp| {
            let result = runtime::spawn(async move {
                helix::ensure_valid(&runtime::http(), &token).await
            })
            .await;
            let offline = result.as_ref().err().is_some_and(is_offline);
            if offline {
                log::warn!("couldn't check the saved login (offline?), retrying");
                cx.background_executor().timer(std::time::Duration::from_secs(5)).await;
                this.update(cx, |this, cx| this.validate_saved_token(retry, cx)).ok();
                return;
            }
            this.update(cx, |this, cx| match result {
                Ok(token) => this.set_token(token, cx),
                Err(e) => {
                    log::warn!("saved login invalid: {e:#}");
                    this.login = LoginState::Error(format!("{e}"));
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub fn start_login(&mut self, cx: &mut Context<Self>) {
        let client_id = self.client_id();
        if client_id.is_empty() {
            self.login = LoginState::Error("This build has no Twitch Client ID (set OTHER_PLACE_CLIENT_ID in .cargo/config.toml and rebuild).".into());
            cx.notify();
            return;
        }
        self.login = LoginState::Validating;
        cx.notify();
        self.login_task = Some(cx.spawn(async move |this: WeakEntity<AppState>, cx: &mut AsyncApp| {
            let cid = client_id.clone();
            let code = runtime::spawn(async move { helix::start_device_flow(&runtime::http(), &cid).await }).await;
            let code = match code {
                Ok(c) => c,
                Err(e) => {
                    this.update(cx, |this, cx| {
                        this.login = LoginState::Error(format!("{e:#}"));
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            let url = code.verification_uri.clone();
            this.update(cx, |this, cx| {
                this.login = LoginState::AwaitingCode(code.clone());
                cx.open_url(&url);
                cx.notify();
            })
            .ok();
            let token = runtime::spawn(async move {
                helix::poll_device_flow(&runtime::http(), &client_id, &code).await
            })
            .await;
            this.update(cx, |this, cx| match token {
                Ok(t) => this.set_token(t, cx),
                Err(e) => {
                    this.login = LoginState::Error(format!("{e:#}"));
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub fn cancel_login(&mut self, cx: &mut Context<Self>) {
        self.login_task = None;
        self.login = if self.helix.is_some() { LoginState::LoggedIn } else { LoginState::LoggedOut };
        cx.notify();
    }

    fn set_token(&mut self, token: Token, cx: &mut Context<Self>) {
        secrets::set(secrets::LOGIN, &token);
        crate::logging::set_identity(&[&token.login, &token.user_id]);
        self.helix = Some(Helix::new(runtime::http(), token.clone()));
        self.token = Some(token);
        self.login = LoginState::LoggedIn;
        cx.emit(StateEvent::AuthChanged);
        self.load_me(cx);
        self.refresh_follows(cx);
        self.keep_login_fresh(cx);
        cx.notify();
    }

    fn check_login(&mut self) -> Option<LoginCheck> {
        use futures::FutureExt;
        if let Some(r) = &self.renewal {
            return Some(r.clone());
        }
        let token = self.token.clone()?;
        let check = runtime::spawn(async move { helix::ensure_valid(&runtime::http(), &token).await.map_err(|e| format!("{e:#}")) })
            .boxed_local()
            .shared();
        self.renewal = Some(check.clone());
        Some(check)
    }

    fn adopt_token(&mut self, token: Token, cx: &mut Context<Self>) -> bool {
        if self.token.as_ref().is_some_and(|t| t.access_token == token.access_token) {
            return false;
        }
        self.set_token(token, cx);
        true
    }

    fn keep_login_fresh(&mut self, cx: &mut Context<Self>) {
        self.keep_login = Some(cx.spawn(async move |this: WeakEntity<AppState>, cx: &mut AsyncApp| {
            let mut checked = std::time::SystemTime::now();
            loop {
            cx.background_executor().timer(std::time::Duration::from_secs(60)).await;
            if checked.elapsed().unwrap_or_default() < std::time::Duration::from_secs(30 * 60) {
                continue;
            }
            let Ok(Some(check)) = this.update(cx, |this, _| this.check_login()) else { return };
            let result = check.await;
            let done = this.update(cx, |this, cx| {
                this.renewal = None;
                match result {
                    Ok(t) => {
                        let renewed = this.adopt_token(t, cx);
                        if renewed {
                            log::info!("login renewed");
                        }
                        renewed
                    }
                    Err(e) => {
                        log::warn!("login check failed: {e}");
                        false
                    }
                }
            });
            if done.unwrap_or(true) {
                return;
            }
            checked = std::time::SystemTime::now();
            }
        }));
    }

    fn recover_feed(&mut self, error: &anyhow::Error, cx: &mut Context<Self>) {
        let text = format!("{error:#}");
        let auth = text.contains("401");
        self.follows_retry = self.follows_retry.saturating_add(1);
        let secs = (5u64 << self.follows_retry.min(5)).min(120);
        let wait = std::time::Duration::from_secs(secs);
        let reason = if is_offline(error) {
            "couldn't reach twitch. the internet may still be waking up.".to_string()
        } else {
            "twitch didn't answer properly.".to_string()
        };
        self.feed_trouble = Some(if auth { FeedTrouble::Renewing } else { FeedTrouble::Waiting { reason, at: std::time::Instant::now() + wait } });
        cx.notify();
        let check = if auth { self.check_login() } else { None };
        self.follows_retry_task = Some(cx.spawn(async move |this: WeakEntity<AppState>, cx: &mut AsyncApp| {
            if let Some(check) = check {
                let result = check.await;
                let renewed = this.update(cx, |this, cx| {
                    this.renewal = None;
                    this.feed_trouble = Some(FeedTrouble::Retrying { reason: "your twitch login ran out, so it was renewed.".into() });
                    result.is_ok_and(|t| this.adopt_token(t, cx))
                });
                if renewed.unwrap_or(false) {
                    return;
                }
            }
            let until = std::time::Instant::now() + wait;
            while std::time::Instant::now() < until {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| this.refresh_follows(cx)).ok();
        }));
    }

    pub fn renew_login(&mut self, cx: &mut Context<Self>) {
        let Some(token) = self.token.clone() else { return };
        if self.renewed_at.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(120)) {
            self.login = LoginState::Error("Twitch won't accept this login for chat; log in again to chat.".into());
            cx.notify();
            return;
        }
        self.renewed_at = Some(std::time::Instant::now());
        let old = token.access_token.clone();
        let Some(check) = self.check_login() else { return };
        self.login_task = Some(cx.spawn(async move |this: WeakEntity<AppState>, cx: &mut AsyncApp| {
            let result = check.await;
            this.update(cx, |this, cx| match result {
                Ok(t) if t.access_token != old => {
                    this.renewal = None;
                    log::info!("login renewed after chat refused it");
                    this.adopt_token(t, cx);
                }
                Ok(_) => {
                    this.renewal = None;
                    log::warn!("chat refused a login Twitch still calls valid");
                    this.login = LoginState::Error("Twitch won't accept this login for chat; log in again to chat.".into());
                    cx.notify();
                }
                Err(e) => {
                    this.renewal = None;
                    log::warn!("couldn't renew the login: {e}");
                    this.login = LoginState::Error(format!("{e}"));
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub fn logout(&mut self, cx: &mut Context<Self>) {
        secrets::remove(secrets::LOGIN);
        self.token = None;
        self.helix = None;
        self.me = None;
        self.follows.clear();
        self.live.clear();
        self.login = LoginState::LoggedOut;
        cx.emit(StateEvent::AuthChanged);
        cx.notify();
    }

    fn load_me(&mut self, cx: &mut Context<Self>) {
        let Some(helix) = self.helix.clone() else { return };
        let id = helix.token().user_id.clone();
        cx.spawn(async move |this: WeakEntity<AppState>, cx: &mut AsyncApp| {
            let me = runtime::spawn(async move { helix.users_by_id(&[id]).await }).await;
            if let Ok(mut users) = me {
                this.update(cx, |this, cx| {
                    this.me = users.pop();
                    if let Some(me) = &this.me {
                        crate::logging::set_identity(&[&me.display_name]);
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub fn refresh_follows(&mut self, cx: &mut Context<Self>) {
        let Some(helix) = self.helix.clone() else { return };
        self.follows_loading = self.follows.is_empty();
        if let Some(FeedTrouble::Waiting { reason, .. }) = &self.feed_trouble {
            self.feed_trouble = Some(FeedTrouble::Retrying { reason: reason.clone() });
        }
        cx.notify();
        cx.spawn(async move |this: WeakEntity<AppState>, cx: &mut AsyncApp| {
            let result = runtime::spawn(async move {
                let (follows, live) = tokio::join!(helix.followed_channels(), helix.followed_streams());
                let follows = follows?;
                let live = live?;
                let ids: Vec<String> = follows.iter().map(|f| f.broadcaster_id.clone()).collect();
                let users = helix.users_by_id(&ids).await.unwrap_or_default();
                anyhow::Ok((follows, live, users))
            })
            .await;
            this.update(cx, |this, cx| {
                this.follows_loading = false;
                match result {
                    Ok((follows, live, users)) => {
                        this.follows_retry = 0;
                        this.feed_trouble = None;
                        this.follows = follows;
                        this.live = live;
                        for u in users {
                            this.users.insert(u.id.clone(), u);
                        }
                    }
                    Err(e) => {
                        log::warn!("following feed: {e:#}");
                        this.follows_loading = this.follows.is_empty();
                        this.recover_feed(&e, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn refresh_live(&mut self, cx: &mut Context<Self>) {
        let Some(helix) = self.helix.clone() else { return };
        cx.spawn(async move |this: WeakEntity<AppState>, cx: &mut AsyncApp| {
            let live = runtime::spawn(async move { helix.followed_streams().await }).await;
            this.update(cx, |this, cx| match live {
                Ok(live) => {
                    this.live = live;
                    cx.notify();
                }
                Err(e) => {
                    log::warn!("live follows: {e:#}");
                    if this.follows_retry_task.is_none() || this.follows_retry == 0 {
                        this.recover_feed(&e, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn refresh_popular(&mut self, cx: &mut Context<Self>) {
        self.popular_loading = true;
        self.popular_error = false;
        cx.notify();
        cx.spawn(async move |this: WeakEntity<AppState>, cx: &mut AsyncApp| {
            let (streams, games) = runtime::spawn(async move {
                let http = runtime::http();
                tokio::join!(twitch::gql::top_streams(&http, 30), twitch::gql::top_games(&http, 30))
            })
            .await;
            this.update(cx, |this, cx| {
                this.popular_loading = false;
                match streams {
                    Ok(s) => {
                        this.popular = s;
                        this.popular_error = false;
                    }
                    Err(e) => {
                        log::warn!("top streams: {e:#}");
                        this.popular_error = true;
                    }
                }
                match games {
                    Ok(g) => this.top_games = g,
                    Err(e) => log::warn!("top games: {e:#}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn is_following(&self, user_id: &str) -> bool {
        self.follows.iter().any(|f| f.broadcaster_id == user_id)
    }
}
