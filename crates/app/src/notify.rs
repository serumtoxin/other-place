use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext, AsyncApp, Context, Entity, Global, InteractiveElement, IntoElement,
    ParentElement, Pixels, Point, Render, SharedString, StatefulInteractiveElement, Styled, Task,
    WeakEntity, Window, div, prelude::*, px,
};

use crate::nav::{self, NavRequest};
use crate::player_view::WatchInfo;
use crate::runtime;
use crate::state::AppState;
use crate::theme;
use crate::widgets;

#[cfg(target_os = "linux")]
mod dbus;
#[cfg(target_os = "windows")]
mod toast;

#[cfg(any(target_os = "linux", target_os = "windows"))]
const APP_ID: &str = "dev.otherplace.OtherPlace";

const POLL: Duration = Duration::from_secs(60);
const RESTART_GRACE: Duration = Duration::from_secs(600);
const TOAST_SECS: u64 = 10;

#[derive(Default)]
struct Seen {
    live: Option<(String, String)>,
    offline_at: Option<Instant>,
    pending_game: Option<String>,
}

struct Toast {
    id: u64,
    target: Target,
    avatar: Option<String>,
    title: String,
    body: String,
}

enum Target {
    Channel(String),
    Link(String),
    UpdateAvailable(crate::updates::AvailableUpdate),
    Updating,
    UpdateFailed(crate::updates::AvailableUpdate),
    Nothing,
}

pub struct Notifier {
    app_state: Entity<AppState>,
    seen: HashMap<String, Seen>,
    primed: bool,
    toasts: Vec<Toast>,
    next_toast: u64,
    popover: Option<(String, String, Point<Pixels>)>,
    _poll: Task<()>,
}

struct GlobalNotifier(Entity<Notifier>);
impl Global for GlobalNotifier {}

pub fn init(cx: &mut App) -> Entity<Notifier> {
    let app_state = AppState::global(cx);
    let n = cx.new(|cx| {
        let poll = cx.spawn(async move |this: WeakEntity<Notifier>, cx: &mut AsyncApp| loop {
            if this.update(cx, |this, cx| this.poll(cx)).is_err() {
                break;
            }
            cx.background_executor().timer(POLL).await;
        });
        Notifier { app_state, seen: HashMap::new(), primed: false, toasts: Vec::new(), next_toast: 0, popover: None, _poll: poll }
    });
    cx.set_global(GlobalNotifier(n.clone()));
    n
}

impl Notifier {
    pub fn global(cx: &App) -> Entity<Notifier> {
        cx.global::<GlobalNotifier>().0.clone()
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        let channels: Vec<String> = self
            .app_state
            .read(cx)
            .settings
            .notifications
            .channels
            .iter()
            .filter(|(_, c)| c.live || c.game_changes)
            .map(|(l, _)| l.clone())
            .take(100)
            .collect();
        if channels.is_empty() {
            self.primed = true;
            return;
        }
        cx.spawn(async move |this: WeakEntity<Notifier>, cx: &mut AsyncApp| {
            let status = runtime::spawn(async move { twitch::gql::live_status(&runtime::http(), &channels).await }).await;
            match status {
                Ok(list) => {
                    this.update(cx, |this, cx| this.apply(list, cx)).ok();
                }
                Err(e) => log::warn!("notifications: status check failed: {e:#}"),
            }
        })
        .detach();
    }

    fn apply(&mut self, list: Vec<twitch::gql::LiveStatus>, cx: &mut Context<Self>) {
        let settings = self.app_state.read(cx).settings.notifications.clone();
        let watching = crate::chat::dock::ChatDock::try_global(cx).and_then(|d| d.read(cx).watching_channel());
        let first = !self.primed;
        self.primed = true;
        for st in list {
            let prefs = settings.channels.get(&st.login).cloned().unwrap_or_default();
            let seen = self.seen.entry(st.login.clone()).or_default();
            let announce = step(seen, st.stream.as_ref(), first, &prefs, &st.display_name, Instant::now());
            if let Some((title, body)) = announce {
                if watching.as_deref() == Some(st.login.as_str()) {
                    continue;
                }
                self.announce(&st.login, st.avatar.clone(), title, body, &settings, cx);
            }
        }
        cx.notify();
    }

    fn announce(&mut self, login: &str, avatar: String, title: String, body: String, settings: &crate::settings::NotificationSettings, cx: &mut Context<Self>) {
        crate::sound::play(&settings.sound);
        let in_menu_bar = cx.windows().is_empty();
        if settings.system || in_menu_bar {
            system_notification(&title, &body, login);
        }
        if in_menu_bar {
            return;
        }
        self.next_toast += 1;
        let id = self.next_toast;
        self.toasts.push(Toast { id, target: Target::Channel(login.to_string()), avatar: Some(avatar), title, body });
        cx.spawn(async move |this: WeakEntity<Notifier>, cx: &mut AsyncApp| {
            cx.background_executor().timer(Duration::from_secs(TOAST_SECS)).await;
            this.update(cx, |this, cx| {
                this.toasts.retain(|t| t.id != id);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn app_notice(&mut self, title: String, body: String, link: Option<String>, cx: &mut Context<Self>) {
        self.next_toast += 1;
        let id = self.next_toast;
        self.toasts.push(Toast { id, target: link.map_or(Target::Nothing, Target::Link), avatar: None, title, body });
        cx.notify();
    }

    pub fn update_available(&mut self, update: crate::updates::AvailableUpdate, cx: &mut Context<Self>) -> bool {
        if self.toasts.iter().any(|t| matches!(t.target, Target::Updating)) {
            return false;
        }
        self.toasts.retain(|t| {
            !matches!(t.target, Target::UpdateAvailable(_) | Target::UpdateFailed(_))
        });
        self.next_toast += 1;
        let id = self.next_toast;
        let title = update.title();
        let body = update.prompt_body();
        self.toasts.push(Toast { id, target: Target::UpdateAvailable(update), avatar: None, title, body });
        cx.notify();
        true
    }

    pub fn set_update_progress(&mut self, id: u64, title: String, body: String, cx: &mut Context<Self>) {
        if let Some(t) = self.toasts.iter_mut().find(|t| t.id == id) {
            t.target = Target::Updating;
            t.title = title;
            t.body = body;
        } else {
            self.toasts.push(Toast { id, target: Target::Updating, avatar: None, title, body });
        }
        cx.notify();
    }

    pub fn set_update_failed(
        &mut self,
        id: u64,
        title: String,
        body: String,
        update: crate::updates::AvailableUpdate,
        cx: &mut Context<Self>,
    ) {
        if let Some(t) = self.toasts.iter_mut().find(|t| t.id == id) {
            t.target = Target::UpdateFailed(update);
            t.title = title;
            t.body = body;
        } else {
            self.toasts.push(Toast { id, target: Target::UpdateFailed(update), avatar: None, title, body });
        }
        cx.notify();
    }

    pub fn open_popover(&mut self, login: &str, name: &str, at: Point<Pixels>, cx: &mut Context<Self>) {
        let login = login.to_lowercase();
        if crate::clicks::just_dismissed(&format!("notify:{login}")) {
            return;
        }
        self.popover = Some((login, name.to_string(), at));
        cx.notify();
    }

    fn update_channel(&self, login: &str, name: &str, cx: &mut Context<Self>, f: impl FnOnce(&mut crate::settings::ChannelNotify)) {
        let (login, name) = (login.to_string(), name.to_string());
        self.app_state.update(cx, |s, cx| {
            s.update_settings(cx, |st| {
                let c = st.notifications.channels.entry(login.clone()).or_default();
                c.name = name;
                f(c);
                if !c.live && !c.game_changes {
                    st.notifications.channels.remove(&login);
                }
            })
        });
    }

    fn render_popover(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (login, name, at) = self.popover.clone()?;
        let prefs = self.app_state.read(cx).settings.notifications.channels.get(&login).cloned().unwrap_or_default();
        let this = cx.entity();
        let check = |id: &'static str, label: String, on: bool, f: fn(&mut crate::settings::ChannelNotify, bool)| {
            let (login, name, this) = (login.clone(), name.clone(), this.clone());
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .text_size(px(theme::text::LG))
                .text_color(theme::text())
                .child(label)
                .child(widgets::toggle(id, on, move |v, _, cx| {
                    this.update(cx, |this, cx| this.update_channel(&login, &name, cx, |c| f(c, v)));
                }))
        };
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window_with_margin(px(8.)).child(
                    div()
                        .id("notify-popover")
                        .occlude()
                        .w(px(270.))
                        .flex()
                        .flex_col()
                        .gap_3()
                        .p_3()
                        .rounded(theme::radius_md())
                        .bg(theme::surface_2())
                        .shadow(theme::popover_shadow())
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            if let Some((login, ..)) = this.popover.take() {
                                crate::clicks::dismissed(format!("notify:{login}"));
                            }
                            cx.notify();
                        }))
                        .child(widgets::section_title(format!("Notifications · {name}")))
                        .child(check("notify-live", "When they go live".into(), prefs.live, |c, v| c.live = v))
                        .child(check("notify-game", "When they change game".into(), prefs.game_changes, |c, v| c.game_changes = v))
                        .child(div().text_size(px(theme::text::MD)).line_height(px(16.)).text_color(theme::text_dim()).child("Checked every minute. Restarts and brief game switches are ignored.")),
                ),
            )
            .with_priority(5)
            .into_any_element(),
        )
    }
}

impl Render for Notifier {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let popover = self.render_popover(cx);
        let toasts: Vec<AnyElement> = self
            .toasts
            .iter()
            .map(|t| {
                let id = t.id;
                let picture = match &t.avatar {
                    Some(avatar) => widgets::live_avatar(avatar.clone(), px(40.), true).into_any_element(),
                    None => {
                        let frog = crate::app_icon::size(32., 32.);
                        div()
                            .size(px(40.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(gpui::img(crate::app_icon::image()).w(frog.width).h(frog.height))
                            .into_any_element()
                    }
                };
                let clickable = matches!(t.target, Target::Channel(_) | Target::Link(_));
                let updating = matches!(t.target, Target::Updating);
                let actions: Option<AnyElement> = match &t.target {
                    Target::UpdateAvailable(update) => {
                        let can_install = update.can_install();
                        let update = update.clone();
                        Some(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .pt_1()
                                .child(widgets::button(
                                    ("toast-update-now", id),
                                    if can_install { "Update now" } else { "Download" },
                                    widgets::ButtonStyle::Primary,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if can_install {
                                            this.set_update_progress(
                                                id,
                                                format!("Updating to {}…", update.label),
                                                "Starting download…".into(),
                                                cx,
                                            );
                                            crate::updates::start_install(update.clone(), id, cx);
                                        } else {
                                            cx.open_url(&update.html_url);
                                            this.toasts.retain(|t| t.id != id);
                                            cx.notify();
                                        }
                                    }),
                                ))
                                .child(widgets::button(
                                    ("toast-update-later", id),
                                    "Not right now",
                                    widgets::ButtonStyle::Secondary,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toasts.retain(|t| t.id != id);
                                        cx.notify();
                                    }),
                                ))
                                .into_any_element(),
                        )
                    }
                    Target::UpdateFailed(update) => {
                        let update_retry = update.clone();
                        let url = update.html_url.clone();
                        Some(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .pt_1()
                                .child(widgets::button(
                                    ("toast-update-retry", id),
                                    "Retry",
                                    widgets::ButtonStyle::Primary,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.set_update_progress(
                                            id,
                                            format!("Updating to {}…", update_retry.label),
                                            "Starting download…".into(),
                                            cx,
                                        );
                                        crate::updates::start_install(update_retry.clone(), id, cx);
                                    }),
                                ))
                                .child(widgets::button(
                                    ("toast-update-dl", id),
                                    "Download",
                                    widgets::ButtonStyle::Secondary,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.open_url(&url);
                                        this.toasts.retain(|t| t.id != id);
                                        cx.notify();
                                    }),
                                ))
                                .into_any_element(),
                        )
                    }
                    _ => None,
                };
                let click_target = match &t.target {
                    Target::Channel(login) => Some(Target::Channel(login.clone())),
                    Target::Link(url) => Some(Target::Link(url.clone())),
                    _ => None,
                };
                let card_w = if actions.is_some() || updating { px(350.) } else { px(320.) };
                div()
                    .id(("toast", t.id))
                    .occlude()
                    .w(card_w)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded(theme::radius_md())
                    .bg(theme::surface_2())
                    .shadow(theme::popover_shadow())
                    .when(clickable, |d| d.cursor_pointer().hover(|s| s.bg(theme::hover())))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(picture)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(if t.avatar.is_some() {
                                        widgets::fit_text("toast-title", t.title.clone(), 1)
                                            .text_size(px(theme::text::LG))
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(theme::text())
                                            .into_any_element()
                                    } else {
                                        div().text_size(px(theme::text::LG)).font_weight(gpui::FontWeight::BOLD).text_color(theme::text()).child(t.title.clone()).into_any_element()
                                    })
                                    .child(if t.avatar.is_some() {
                                        widgets::fit_text("toast-body", t.body.clone(), 1)
                                            .text_size(px(theme::text::MD))
                                            .text_color(theme::text_muted())
                                            .into_any_element()
                                    } else {
                                        div().text_size(px(theme::text::MD)).text_color(theme::text_muted()).child(t.body.clone()).into_any_element()
                                    }),
                            )
                            .when(!updating, |d| {
                                d.child(widgets::icon_button(("toast-close", t.id), "x", cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toasts.retain(|t| t.id != id);
                                    cx.notify();
                                })))
                            }),
                    )
                    .children(actions)
                    .when_some(click_target, |d, target| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            match &target {
                                Target::Channel(login) => nav::navigate(cx, NavRequest::Watch(WatchInfo::live(login))),
                                Target::Link(url) => cx.open_url(url),
                                _ => return,
                            }
                            this.toasts.retain(|t| t.id != id);
                            cx.notify();
                        }))
                    })
                    .into_any_element()
            })
            .collect();
        div()
            .absolute()
            .top(px(60.))
            .right(px(16.))
            .flex()
            .flex_col()
            .gap_2()
            .children(toasts)
            .children(popover)
    }
}

fn step(
    seen: &mut Seen,
    stream: Option<&(String, String, String)>,
    first: bool,
    prefs: &crate::settings::ChannelNotify,
    name: &str,
    now: Instant,
) -> Option<(String, String)> {
    let mut announce = None;
    match (&seen.live, stream) {
        (None, Some((id, title, game))) => {
            let restart = seen.offline_at.is_some_and(|t| now.duration_since(t) < RESTART_GRACE);
            if !first && !restart && prefs.live {
                let body = if game.is_empty() { title.clone() } else { format!("{game} · {title}") };
                announce = Some((format!("{name} is live"), body));
            }
            seen.live = Some((id.clone(), game.clone()));
            seen.pending_game = None;
        }
        (Some(_), None) => {
            seen.live = None;
            seen.offline_at = Some(now);
            seen.pending_game = None;
        }
        (Some((_, old_game)), Some((id, title, game))) => {
            if game != old_game {
                if seen.pending_game.as_deref() == Some(game.as_str()) {
                    if prefs.game_changes {
                        announce = Some((format!("{name} switched to {game}"), title.clone()));
                    }
                    seen.live = Some((id.clone(), game.clone()));
                    seen.pending_game = None;
                } else {
                    seen.pending_game = Some(game.clone());
                }
            } else {
                seen.pending_game = None;
            }
        }
        (None, None) => {}
    }
    announce
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(id: &str, game: &str) -> Option<(String, String, String)> {
        Some((id.into(), "title".into(), game.into()))
    }

    #[test]
    fn smart_rules() {
        let prefs = crate::settings::ChannelNotify { name: "x".into(), live: true, game_changes: true };
        let t0 = Instant::now();
        let mut s = Seen::default();
        assert!(step(&mut s, live("1", "A").as_ref(), true, &prefs, "X", t0).is_none());
        assert!(step(&mut s, live("1", "B").as_ref(), false, &prefs, "X", t0).is_none());
        assert!(step(&mut s, live("1", "A").as_ref(), false, &prefs, "X", t0).is_none());
        assert!(step(&mut s, live("1", "C").as_ref(), false, &prefs, "X", t0).is_none());
        assert_eq!(step(&mut s, live("1", "C").as_ref(), false, &prefs, "X", t0).unwrap().0, "X switched to C");
        assert!(step(&mut s, live("1", "C").as_ref(), false, &prefs, "X", t0).is_none());
        assert!(step(&mut s, None, false, &prefs, "X", t0).is_none());
        assert!(step(&mut s, live("2", "C").as_ref(), false, &prefs, "X", t0 + Duration::from_secs(120)).is_none());
        step(&mut s, None, false, &prefs, "X", t0 + Duration::from_secs(200));
        let later = t0 + Duration::from_secs(200 + 3600);
        assert_eq!(step(&mut s, live("3", "D").as_ref(), false, &prefs, "X", later).unwrap().0, "X is live");
        let off = crate::settings::ChannelNotify { live: false, ..prefs.clone() };
        let mut s2 = Seen::default();
        step(&mut s2, None, true, &off, "X", t0);
        assert!(step(&mut s2, live("9", "A").as_ref(), false, &off, "X", t0).is_none());
    }
}

pub fn bell(id: impl Into<gpui::ElementId>, login: &str, name: &str, cx: &App) -> gpui::Stateful<gpui::Div> {
    bell_button(id, login, name, None, cx)
}

/// Notification bell for a button that sits on a picture or video.
pub fn bell_on_picture(
    id: impl Into<gpui::ElementId>,
    login: &str,
    name: &str,
    focus: gpui::FocusHandle,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    bell_button(id, login, name, Some(focus), cx)
}

fn bell_button(
    id: impl Into<gpui::ElementId>,
    login: &str,
    name: &str,
    focus: Option<gpui::FocusHandle>,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let login_l = login.to_lowercase();
    let on = AppState::global(cx).read(cx).settings.notifications.channels.get(&login_l).is_some_and(|c| c.live || c.game_changes);
    let name = name.to_string();
    let tip: SharedString = if on { "Notifications on (click to change)".into() } else { "Get notified when they go live".into() };
    let tint = if on { theme::accent_ink() } else { theme::text() };
    let on_click = move |e: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut gpui::App| {
        let pos = e.position();
        let (login, name) = (login_l.clone(), name.clone());
        Notifier::global(cx).update(cx, |n, cx| n.open_popover(&login, &name, pos, cx));
    };
    let button = match focus {
        Some(focus) => widgets::icon_button_on_picture_tinted(id, "bell", tint, false, focus, on_click),
        None => widgets::icon_button_tinted(id, "bell", tint, on_click),
    };
    button.tooltip(move |_, cx| widgets::Tooltip::view(tip.clone(), cx))
}

pub fn system_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS notifications"
    } else if cfg!(target_os = "windows") {
        "Windows notifications"
    } else {
        "Desktop notifications"
    }
}

pub fn system_note() -> &'static str {
    if cfg!(target_os = "macos") {
        "Also post to Notification Center (in-app pop-ups always show; with the window closed, alerts always go there)"
    } else if cfg!(target_os = "windows") {
        "Also show a Windows notification; click it to open the channel (in-app pop-ups always show)"
    } else {
        "Also show a notification through your desktop's notification service; click it to open the channel (in-app pop-ups always show)"
    }
}

pub fn init_system(on_click: fn(String)) {
    #[cfg(target_os = "macos")]
    crate::mac::init_notifications(on_click);
    #[cfg(target_os = "linux")]
    dbus::init(on_click);
    #[cfg(target_os = "windows")]
    toast::init(on_click);
}

fn system_notification(title: &str, body: &str, login: &str) {
    #[cfg(target_os = "linux")]
    dbus::post(title, body, login);
    #[cfg(target_os = "windows")]
    if !toast::post(title, body, login) {
        log::warn!("notification not shown: Windows toasts aren't running");
    }
    #[cfg(target_os = "macos")]
    {
        if crate::mac::post_notification(title, body, login) {
            return;
        }
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("display notification \"{}\" with title \"Other Place\" subtitle \"{}\"", esc(body), esc(title));
        if let Err(e) = std::process::Command::new("osascript").args(["-e", &script]).spawn() {
            log::warn!("notification failed: {e}");
        }
    }
}
