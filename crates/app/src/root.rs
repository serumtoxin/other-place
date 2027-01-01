use std::time::{Duration, Instant};

use gpui::{
    AnyView, App, AppContext, Context, Entity, InteractiveElement, IntoElement, KeyBinding,
    ParentElement, Render, StyleRefinement, Styled, Window, actions, div, prelude::*, px,
};

use crate::frog;
use crate::nav::{self, NavRequest};
use crate::pages::browse::{BrowsePage, CategoryPage};
use crate::pages::following::FollowingPage;
use crate::pages::history::HistoryPage;
use crate::pages::profile::ProfilePage;
use crate::pages::settings::SettingsPage;
use crate::pages::watch::{WatchEvent, WatchPage};
use crate::player_view::WatchInfo;
use crate::sidebar::{ActivePage, Sidebar};
use crate::state::AppState;
use crate::theme;
use crate::topbar::TopBar;
use crate::userdata::HistoryKind;

actions!(other_place, [GoBack, Quit, NextChatTab, PrevChatTab, SearchChat, CloseSettings, OpenSettings, TogglePalette, ToggleVertical, FocusNextStop, FocusPrevStop, RestorePip]);

pub fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([
        crate::key_binding("secondary-[", GoBack, None, cx),
        KeyBinding::new("alt-left", GoBack, Some("Root")),
        crate::key_binding("secondary-q", Quit, None, cx),
        KeyBinding::new("ctrl-tab", NextChatTab, None),
        KeyBinding::new("ctrl-shift-tab", PrevChatTab, None),
        KeyBinding::new("ctrl-f", SearchChat, None),
        KeyBinding::new("cmd-f", SearchChat, None),
        KeyBinding::new("escape", CloseSettings, Some("Root")),
        crate::key_binding("secondary-,", crate::root::OpenSettings, None, cx),
        crate::key_binding("secondary-k", TogglePalette, None, cx),
        KeyBinding::new("v", ToggleVertical, Some("Root && !TextInput")),
        KeyBinding::new("p", RestorePip, Some("Root && !TextInput")),
        KeyBinding::new("tab", FocusNextStop, Some("Root && !TextInput")),
        KeyBinding::new("shift-tab", FocusPrevStop, Some("Root && !TextInput")),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit());
}

#[derive(Clone, Debug, PartialEq)]
enum Route {
    Browse,
    Category(String),
    Following,
    Tv,
    History,
    Profile(String),
    Watch,
}

pub struct Root {
    route: Route,
    back_stack: Vec<Route>,
    topbar: Entity<TopBar>,
    sidebar: Entity<Sidebar>,
    browse: Entity<BrowsePage>,
    category: Option<Entity<CategoryPage>>,
    following: Entity<FollowingPage>,
    history: Entity<HistoryPage>,
    settings: Entity<SettingsPage>,
    focus: gpui::FocusHandle,
    resizing_chat: bool,
    settings_open: bool,
    tv: Entity<crate::pages::tv::TvPage>,
    profile: Option<Entity<ProfilePage>>,
    watch: Entity<WatchPage>,
    palette: Entity<crate::palette::Palette>,
    page_fade: Option<PageFade>,
    opened_from: Option<Route>,
}

const PAGE_FADE_MS: f32 = 130.;
const PAGE_FADE_LEAD_MS: u64 = 10;

#[derive(Clone, Copy)]
struct PageFade {
    from: f32,
    start: Instant,
    ms: f32,
}

impl PageFade {
    fn alpha(&self, now: Instant) -> f32 {
        let t = (now.saturating_duration_since(self.start).as_secs_f32() * 1000. / self.ms).clamp(0., 1.);
        self.from + (1. - self.from) * (1. - (1. - t).powi(3))
    }

    fn done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start).as_secs_f32() * 1000. >= self.ms
    }
}

fn debug_open_request(target: &str) -> Option<NavRequest> {
    let info = |kind, spec: &str| {
        let (spec, start) = spec.split_once('@').map_or((spec, 0.0), |(s, t)| (s, t.parse().unwrap_or(0.0)));
        let (id, login) = spec.split_once(':').unwrap_or((spec, ""));
        WatchInfo { kind, id: id.to_string(), start, ..WatchInfo::live(login) }
    };
    match target.split_once(':')? {
        ("watch", c) => Some(NavRequest::Watch(WatchInfo::live(c))),
        ("profile", c) => Some(NavRequest::Profile(c.to_string())),
        ("vod", id) => Some(NavRequest::Watch(info(HistoryKind::Vod, id))),
        ("clip", slug) => Some(NavRequest::Watch(info(HistoryKind::Clip, slug))),
        ("category", name) => Some(NavRequest::Category(name.to_string())),
        ("page", "browse") => Some(NavRequest::Browse),
        ("page", "following") => Some(NavRequest::Following),
        ("page", "tv") => Some(NavRequest::Tv),
        ("page", "history") => Some(NavRequest::History),
        ("page", "settings") => Some(NavRequest::Settings),
        _ => None,
    }
}

impl Root {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let nav_hub = nav::init(cx);
        cx.subscribe_in(&nav_hub, window, |this: &mut Root, _, req: &NavRequest, window, cx| {
            this.navigate(req.clone(), window, cx)
        })
        .detach();
        let app_state = AppState::global(cx);
        let appearance = window.appearance();
        app_state.update(cx, |s, cx| s.set_system_appearance(appearance, cx));
        window
            .observe_window_appearance(move |window, cx| {
                let appearance = window.appearance();
                app_state.update(cx, |s, cx| s.set_system_appearance(appearance, cx));
            })
            .detach();
        cx.observe_window_appearance(window, |_, _, cx| cx.notify()).detach();
        cx.observe_window_bounds(window, |_, _, cx| cx.notify()).detach();
        cx.observe_window_activation(window, |_, window, _| {
            if window.is_window_active() {
                crate::updates::window_active();
            }
        })
        .detach();
        crate::chat::dock::init(window, cx);
        let watch = cx.new(|cx| WatchPage::new(window, cx));
        cx.observe(&AppState::global(cx), |_, _, cx| cx.notify()).detach();
        let tv = cx.new(crate::pages::tv::TvPage::new);
        cx.subscribe_in(&tv, window, |this: &mut Root, _, ev: &crate::pages::tv::TvEvent, window, cx| {
            if matches!(ev, crate::pages::tv::TvEvent::ReturnedFromPip) {
                this.restore_player_focus(window, cx);
            }
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&watch, window, |this: &mut Root, _, ev: &WatchEvent, window, cx| {
            match ev {
                WatchEvent::PipClosed if this.route != Route::Watch => this.watch.update(cx, |w, cx| w.stop(window, cx)),
                WatchEvent::PipClosed => this.restore_player_focus(window, cx),
                WatchEvent::ReturnFromPip => {
                    this.set_route(Route::Watch, true, window, cx);
                    this.restore_player_focus(window, cx);
                }
                WatchEvent::TabsChanged => this.sync_watching(cx),
                WatchEvent::Closed => {
                    this.go_back(&GoBack, window, cx);
                    if this.route == Route::Watch {
                        this.set_route(Route::Browse, true, window, cx);
                    }
                }
                _ => {}
            }
            cx.notify();
        })
        .detach();

        let open = std::env::var("OTHER_PLACE_OPEN").ok();
        let list = |prefix: &str| open.as_deref().and_then(|v| v.strip_prefix(prefix)).map(|s| s.split(',').map(str::to_string).collect::<Vec<_>>());
        if let Some(chans) = list("multi:") {
            cx.defer_in(window, move |this: &mut Root, window, cx| {
                this.navigate(NavRequest::Watch(WatchInfo::live(&chans[0])), window, cx);
                for c in &chans[1..] {
                    this.watch.update(cx, |w, cx| w.add_stream(c, window, cx));
                }
            });
        } else if let Some(chans) = list("tabs:") {
            cx.defer_in(window, move |this: &mut Root, window, cx| {
                this.navigate(NavRequest::Watch(WatchInfo::live(&chans[0])), window, cx);
                for c in &chans[1..] {
                    this.navigate(NavRequest::WatchInNewTab(WatchInfo::live(c)), window, cx);
                }
            });
        } else if let Some(req) = open.as_deref().and_then(debug_open_request) {
            cx.defer_in(window, move |this: &mut Root, window, cx| this.navigate(req, window, cx));
        }

        let logged_in = AppState::global(cx).read(cx).token.is_some();
        let route = if logged_in { Route::Following } else { Route::Browse };
        let sidebar = cx.new(Sidebar::new);
        let start_active = active_page(&route);
        sidebar.update(cx, |s, _| s.active = start_active);
        let palette = cx.new(|cx| crate::palette::Palette::new(window, cx));
        cx.subscribe_in(&palette, window, |this: &mut Root, _, _: &crate::palette::PaletteEvent, window, cx| {
            window.focus(&this.focus, cx);
            cx.notify();
        })
        .detach();
        Self {
            palette,
            route,
            back_stack: Vec::new(),
            topbar: cx.new(|cx| {
                let mut t = TopBar::new(window, cx);
                t.active = start_active;
                t.watching = watch.read(cx).has_tabs(cx);
                t
            }),
            sidebar,
            browse: cx.new(BrowsePage::new),
            category: None,
            following: cx.new(|cx| FollowingPage::new(window, cx)),
            history: cx.new(HistoryPage::new),
            focus: cx.focus_handle(),
            resizing_chat: false,
            settings_open: false,
            tv,
            settings: cx.new(|cx| SettingsPage::new(window, cx)),
            profile: None,
            watch,
            page_fade: None,
            opened_from: None,
        }
    }

    fn set_settings_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.settings_open == open {
            return;
        }
        self.settings_open = open;
        self.topbar.update(cx, |t, cx| {
            t.settings_open = open;
            cx.notify();
        });
        cx.notify();
    }

    fn set_route(&mut self, route: Route, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        if route == self.route {
            return;
        }
        let fade = !matches!(self.route, Route::Watch | Route::Tv) && !matches!(route, Route::Watch | Route::Tv);
        if fade && !cx.reduce_motion() {
            let now = Instant::now();
            let from = match self.page_fade {
                Some(prev) if !prev.done(now) => prev.alpha(now),
                _ => 0.,
            };
            self.page_fade = Some(PageFade {
                from,
                start: now - Duration::from_millis(PAGE_FADE_LEAD_MS),
                ms: PAGE_FADE_MS,
            });
        } else {
            self.page_fade = None;
        }
        if self.route == Route::Tv && route != Route::Tv {
            self.tv.update(cx, |t, cx| t.leave(cx));
        }
        if route == Route::Watch && self.tv.read(cx).in_pip() {
            self.tv.update(cx, |t, cx| t.stop(cx));
        }
        if route == Route::Tv {
            if self.route == Route::Watch || self.watch.read(cx).in_pip() {
                self.watch.update(cx, |w, cx| w.stop(window, cx));
            }
            self.tv.update(cx, |t, cx| t.start(window, cx));
        }
        if self.route == Route::Watch && route != Route::Watch {
            self.frog_leaves(&route, cx);
            if self.watch.read(cx).in_pip() {
                self.watch.update(cx, |w, cx| {
                    if w.theater {
                        w.toggle_theater(cx);
                    }
                });
            } else {
                self.watch.update(cx, |w, cx| w.stop(window, cx));
            }
        }
        match &route {
            Route::Profile(login) => {
                if !self.profile.as_ref().is_some_and(|p| p.read(cx).login == *login) {
                    let login = login.clone();
                    self.profile = Some(cx.new(|cx| ProfilePage::new(&login, cx)));
                }
            }
            Route::Category(name) => {
                if !self.category.as_ref().is_some_and(|p| p.read(cx).name == *name) {
                    let name = name.clone();
                    self.category = Some(cx.new(|cx| CategoryPage::new(&name, cx)));
                }
            }
            _ => {}
        }
        if push {
            let prev = std::mem::replace(&mut self.route, route);
            self.back_stack.push(prev);
            if self.back_stack.len() > 50 {
                self.back_stack.remove(0);
            }
        } else {
            self.route = route;
        }
        let active = active_page(&self.route);
        let watching = self.route == Route::Watch;
        self.sidebar.update(cx, |s, cx| {
            s.active = active;
            s.force_collapsed = watching;
            cx.notify();
        });
        let can_go_back = !self.back_stack.is_empty();
        let has_tabs = self.watch.read(cx).has_tabs(cx);
        self.topbar.update(cx, |t, cx| {
            t.can_go_back = can_go_back;
            t.active = active;
            t.watching = has_tabs;
            cx.notify();
        });
        cx.notify();
    }

    fn watch_floats(&self, cx: &App) -> bool {
        let w = self.watch.read(cx);
        w.fullscreen || w.theater || w.in_pip()
    }

    fn hidden_pip_focus(&self, cx: &App) -> Option<gpui::FocusHandle> {
        match self.route {
            Route::Watch => self.watch.read(cx).pip_player_focus(cx),
            Route::Tv => self.tv.read(cx).pip_player_focus(cx),
            _ => None,
        }
    }

    fn restore_player_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if window.focused(cx).is_some_and(|focused| focused != self.focus) {
            return;
        }
        match self.route {
            Route::Watch if !self.watch.read(cx).in_pip() => {
                self.watch.update(cx, |w, cx| w.focus_active_player(window, cx));
            }
            Route::Tv if !self.tv.read(cx).in_pip() => {
                self.tv.update(cx, |t, cx| t.focus_player(window, cx));
            }
            _ => {}
        }
    }

    fn escape_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.route {
            Route::Watch => self.watch.update(cx, |w, cx| w.escape(window, cx)),
            Route::Tv => self.tv.update(cx, |t, cx| t.escape(window, cx)),
            _ => false,
        }
    }

    /// Shows the player and starts the stream at once; the frog plays on top meanwhile.
    fn enter_watch(
        &mut self,
        info: Option<WatchInfo>,
        window: &mut Window,
        cx: &mut Context<Self>,
        start: impl FnOnce(&mut WatchPage, &mut Window, &mut Context<WatchPage>),
    ) {
        let from = self.route.clone();
        let from_watch = from == Route::Watch;
        let animate = !cx.reduce_motion() && !self.settings_open && from != Route::Tv && !self.watch_floats(cx);
        let prev = self.watch.read(cx).current_frame(cx);
        self.set_route(Route::Watch, true, window, cx);
        self.watch.update(cx, |w, cx| start(w, window, cx));
        let watch = self.watch.read(cx);
        if from_watch && watch.current_frame(cx).is_some() {
            return;
        }
        match watch.shown_stream(cx).filter(|_| animate) {
            Some((key, thumbnail)) => {
                if frog::open(frog::Opening { info, key, thumbnail, from_watch, prev }) {
                    self.opened_from = Some(from);
                }
            }
            None => frog::cancel(),
        }
    }

    /// Call while the player still has its picture.
    fn frog_leaves(&self, to: &Route, cx: &App) {
        match self.watch.read(cx).shown_stream(cx) {
            Some((key, thumbnail)) if !cx.reduce_motion() && *to != Route::Tv && !self.watch_floats(cx) => {
                frog::back(key, thumbnail, self.watch.read(cx).current_frame(cx));
            }
            _ => frog::cancel(),
        }
    }

    fn page_view(&self, route: &Route) -> AnyView {
        match route {
            Route::Browse => self.browse.clone().into(),
            Route::Category(_) => match &self.category {
                Some(p) => p.clone().into(),
                None => self.browse.clone().into(),
            },
            Route::Following => self.following.clone().into(),
            Route::Tv => self.tv.clone().into(),
            Route::History => self.history.clone().into(),
            Route::Profile(_) => match &self.profile {
                Some(p) => p.clone().into(),
                None => self.browse.clone().into(),
            },
            Route::Watch => self.watch.clone().into(),
        }
    }

    fn navigate(&mut self, req: NavRequest, window: &mut Window, cx: &mut Context<Self>) {
        match req {
            NavRequest::Browse => self.set_route(Route::Browse, true, window, cx),
            NavRequest::Category(name) => self.set_route(Route::Category(name), true, window, cx),
            NavRequest::Following => self.set_route(Route::Following, true, window, cx),
            NavRequest::Tv => self.set_route(Route::Tv, true, window, cx),
            NavRequest::ToggleChat => {
                let app = AppState::global(cx);
                app.update(cx, |s, cx| s.update_settings(cx, |st| st.layout.chat_visible = !st.layout.chat_visible));
                cx.notify();
            }
            NavRequest::ToggleVertical => self.toggle_vertical(window, cx),
            NavRequest::History => self.set_route(Route::History, true, window, cx),
            NavRequest::Settings => {
                self.set_settings_open(!self.settings_open, cx);
            }
            NavRequest::Profile(login) => self.set_route(Route::Profile(login.to_lowercase()), true, window, cx),
            NavRequest::Watch(info) => {
                self.enter_watch(Some(info.clone()), window, cx, |w, window, cx| w.open(info, window, cx));
            }
            NavRequest::WatchInNewTab(info) => {
                self.enter_watch(Some(info.clone()), window, cx, |w, window, cx| w.open_in_new_tab(info, window, cx));
            }
            NavRequest::ResumeWatch => {
                self.enter_watch(None, window, cx, |w, window, cx| w.resume(window, cx));
            }
            NavRequest::AddStream(login) => {
                if self.route == Route::Watch || self.watch.read(cx).in_pip() {
                    self.watch.update(cx, |w, cx| w.add_stream(&login, window, cx));
                    self.set_route(Route::Watch, true, window, cx);
                } else if self.watch.read(cx).has_tabs(cx) {
                    self.set_route(Route::Watch, true, window, cx);
                    self.watch.update(cx, |w, cx| {
                        w.resume(window, cx);
                        w.add_stream(&login, window, cx);
                    });
                } else {
                    self.navigate(NavRequest::Watch(WatchInfo::live(&login)), window, cx);
                }
            }
            NavRequest::OpenChatTab(login) => {
                let app = AppState::global(cx);
                if !app.read(cx).settings.layout.chat_visible {
                    app.update(cx, |s, cx| s.update_settings(cx, |st| st.layout.chat_visible = true));
                }
                crate::chat::dock::ChatDock::global(cx).update(cx, |d, cx| d.open_channel_tab(&login, cx));
                cx.notify();
            }
            NavRequest::Back => self.go_back(&GoBack, window, cx),
        }
    }

    fn go_back(&mut self, _: &GoBack, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(route) = self.back_stack.pop() {
            if route == Route::Watch || route == self.route {
                continue;
            }
            self.set_route(route, false, window, cx);
            return;
        }
    }

    fn toggle_vertical(&mut self, window: &Window, cx: &mut Context<Self>) {
        let vp = window.viewport_size();
        let app = AppState::global(cx);
        let currently_vertical = app.read(cx).settings.layout.is_vertical(f32::from(vp.width), f32::from(vp.height));
        let next = if currently_vertical {
            crate::settings::ChatPosition::Side
        } else {
            crate::settings::ChatPosition::Bottom
        };
        app.update(cx, |s, cx| {
            s.update_settings(cx, |st| {
                st.layout.chat_position = next;
                if next == crate::settings::ChatPosition::Bottom {
                    st.layout.chat_visible = true;
                }
            })
        });
        cx.notify();
    }

    fn sync_watching(&mut self, cx: &mut Context<Self>) {
        let has_tabs = self.watch.read(cx).has_tabs(cx);
        self.topbar.update(cx, |t, cx| {
            if t.watching != has_tabs {
                t.watching = has_tabs;
                cx.notify();
            }
        });
    }
}

const PAGE_MIN: f32 = 440.0;
const CHAT_MIN: f32 = 240.0;
const PAGE_MIN_H: f32 = 220.0;
const CHAT_MIN_H: f32 = 160.0;
const CHAT_GRIP: f32 = 4.0;

/// Width below which the page and the narrowest chat column no longer fit
/// side by side next to the folded channel rail.
pub(crate) fn chat_below_width() -> f32 {
    crate::sidebar::width(true) + PAGE_MIN + CHAT_MIN + CHAT_GRIP
}

#[derive(Debug, PartialEq)]
struct Columns {
    rail: bool,
    squeezed: bool,
    chat: f32,
}

fn columns(window: f32, list_shown: bool, rail_pref: bool, chat: Option<f32>) -> Columns {
    let chat_total = |w: f32| if chat.is_some() { w + CHAT_GRIP } else { 0. };
    let saved = chat.unwrap_or(0.);
    let list = |rail: bool| if list_shown { crate::sidebar::width(rail) } else { 0. };
    let squeezed = window - list(false) - chat_total(saved) < PAGE_MIN;
    let rail = rail_pref || squeezed;
    let room = window - list(rail) - PAGE_MIN - CHAT_GRIP;
    let chat = if chat.is_some() { saved.min(room.max(CHAT_MIN)) } else { 0. };
    Columns { rail, squeezed, chat }
}

fn vertical_chat_height(body_h: f32, page_w: f32, saved: Option<f32>, is_video: bool, theater: bool) -> f32 {
    let max_chat = (body_h - PAGE_MIN_H - CHAT_GRIP).max(CHAT_MIN_H).min((body_h - CHAT_GRIP).max(0.0));
    let min_chat = CHAT_MIN_H.min(max_chat);
    if let Some(h) = saved {
        return h.clamp(min_chat, max_chat);
    }
    let desired = if is_video {
        let video_h = page_w * 9.0 / 16.0;
        let chrome_h = if theater {
            0.0
        } else {
            let console_h = if page_w >= theme::breakpoint::MEDIUM { 56.0 } else { 92.0 };
            let info_h = if page_w >= 600.0 { 72.0 } else { 112.0 };
            35.0 + console_h + info_h
        };
        let floor = (body_h * 0.30).max(min_chat);
        (body_h - CHAT_GRIP - (video_h + chrome_h)).max(floor)
    } else {
        (body_h * 0.40).clamp(min_chat, 460.0)
    };
    desired.clamp(min_chat, max_chat)
}

/// Room the chat dock needs at the right edge of the window: window chrome
/// (drag strips) has to stop where the dock starts, or it covers controls the
/// user can see. When chat is docked at the bottom (vertical), it doesn't touch
/// the top edge so no right inset is needed.
fn theater_drag_right(chat_shown: bool, vertical: bool, chat_width: f32) -> f32 {
    if chat_shown && !vertical { chat_width + CHAT_GRIP } else { 0. }
}

fn active_page(route: &Route) -> ActivePage {
    match route {
        Route::Browse | Route::Category(_) => ActivePage::Browse,
        Route::Following => ActivePage::Following,
        Route::Tv => ActivePage::Tv,
        Route::History => ActivePage::History,
        Route::Watch => ActivePage::Watch,
        _ => ActivePage::Other,
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fullscreen = match self.route {
            Route::Watch => self.watch.read(cx).fullscreen || self.watch.read(cx).theater,
            Route::Tv => self.tv.read(cx).fullscreen || self.tv.read(cx).theater,
            _ => false,
        };
        let theater = match self.route {
            Route::Watch => self.watch.read(cx).theater && !self.watch.read(cx).fullscreen,
            Route::Tv => self.tv.read(cx).theater && !self.tv.read(cx).fullscreen,
            _ => false,
        };
        if self.route != Route::Watch
            && (theme::set_chat_backdrop(1.0) | theme::set_chat_chrome_hidden(false) | theme::set_chat_overlay(false))
        {
            let dock = crate::chat::dock::ChatDock::global(cx);
            cx.defer(move |cx| dock.update(cx, |d, cx| d.refresh_chats(cx)));
        }
        let content = self.page_view(&self.route);
        let frog = if frog::active() {
            let watch = self.watch.read(cx);
            let now = frog::Now {
                watching: self.route == Route::Watch,
                key: watch.shown_stream(cx).map(|(key, _)| key),
                arrival: watch.arrival(cx),
                blocked: fullscreen || self.settings_open || self.palette.read(cx).open || cx.reduce_motion(),
            };
            frog::tick(now, window, cx)
        } else {
            frog::Frames::default()
        };
        let fade_now = Instant::now();
        let page_alpha = if let Some(fade) = self.page_fade {
            if cx.reduce_motion() || fade.done(fade_now) {
                self.page_fade = None;
                1.
            } else {
                window.request_animation_frame();
                fade.alpha(fade_now)
            }
        } else {
            1.
        };
        let content: gpui::AnyElement = if self.route == Route::Watch || self.route == Route::Tv {
            content.into_any_element()
        } else {
            div()
                .size_full()
                .opacity(page_alpha)
                .child(content.cached(StyleRefinement::default().size_full()))
                .into_any_element()
        };
        if window
            .focused(cx)
            .is_none_or(|focused| self.hidden_pip_focus(cx).is_some_and(|hidden| focused == hidden))
        {
            window.focus(&self.focus, cx);
        }
        let vp = window.viewport_size();
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let layout = AppState::global(cx).read(cx).settings.layout.clone();
        let saved_chat_width = AppState::global(cx).read(cx).settings.chat.width.clamp(CHAT_MIN, 900.0);
        let saved_chat_height = AppState::global(cx).read(cx).settings.chat.height;
        let watch_hides = (self.route == Route::Watch && self.watch.read(cx).hides_chat_panel(cx))
            || (self.route == Route::Tv && self.tv.read(cx).fullscreen);
        let chat_shown = layout.chat_visible && !watch_hides;
        let vertical = layout.is_vertical(vw, vh);
        let sidebar_pref = layout.sidebar_collapsed || self.sidebar.read(cx).force_collapsed;
        let list_shown = !fullscreen && !layout.sidebar_hidden;
        let cols = columns(vw, list_shown, sidebar_pref, (chat_shown && !vertical).then_some(saved_chat_width));
        let sidebar_width = crate::sidebar::width(cols.rail);
        let chat_width = cols.chat;
        let squeezed = cols.squeezed;
        let page_width = vw - if list_shown { sidebar_width } else { 0. } - if chat_shown && !vertical { chat_width + CHAT_GRIP } else { 0. };
        let body_h = vh - if fullscreen { 0. } else { crate::topbar::height() };
        let is_video_route = matches!(self.route, Route::Watch | Route::Tv);
        let chat_height = if chat_shown && vertical {
            vertical_chat_height(body_h, page_width, saved_chat_height, is_video_route, theater)
        } else {
            0.
        };
        crate::pages::cards::set_page_width(page_width);
        let (page_x, page_y) = (if list_shown { sidebar_width } else { 0. }, if fullscreen { 0. } else { crate::topbar::height() });
        let covering = frog.cover.zip(self.opened_from.as_ref()).map(|(old, route)| {
            let page = self.page_view(route).cached(StyleRefinement::default().size_full());
            div().absolute().inset_0().bg(theme::bg()).occlude().child(
                div()
                    .absolute()
                    .left(px(old.x - page_x))
                    .top(px(old.y - page_y))
                    .w(px(old.w))
                    .h(px(old.h))
                    .child(frog::kept(page, old.w, page_width))
                    .child(div().absolute().inset_0().occlude()),
            )
        });
        let left_strip = frog.strip.map(|at| {
            let strip = self.watch.update(cx, |w, cx| w.left_strip(window, cx));
            div().absolute().left(px(at.x)).top(px(at.y)).w(px(at.w)).child(strip)
        });
        if self.sidebar.read(cx).squeezed != squeezed {
            self.sidebar.update(cx, |s, cx| {
                s.squeezed = squeezed;
                cx.notify();
            });
        }
        let chat_panel = chat_shown.then(|| {
            let dock = crate::chat::dock::ChatDock::global(cx);
            let dock_view = AnyView::from(dock).cached(StyleRefinement::default().size_full());
            if vertical {
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .flex_none()
                    .child(
                        div()
                            .id("chat-resize")
                            .h(px(CHAT_GRIP))
                            .w_full()
                            .cursor(gpui::CursorStyle::ResizeUpDown)
                            .flex()
                            .items_center()
                            .hover(|s| s.bg(theme::hover()))
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                                if ev.click_count >= 2 {
                                    this.resizing_chat = false;
                                    AppState::global(cx).update(cx, |s, cx| s.update_settings(cx, |st| st.chat.height = None));
                                } else {
                                    this.resizing_chat = true;
                                }
                                cx.notify();
                            })),
                    )
                    .child(div().h(px(chat_height)).w_full().child(dock_view))
            } else {
                div()
                    .flex()
                    .h_full()
                    .flex_none()
                    .child(
                        div()
                            .id("chat-resize")
                            .w(px(CHAT_GRIP))
                            .h_full()
                            .cursor(gpui::CursorStyle::ResizeLeftRight)
                            .flex()
                            .justify_center()
                            .hover(|s| s.bg(theme::hover()))
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                                this.resizing_chat = true;
                                cx.notify();
                            })),
                    )
                    .child(div().w(px(chat_width)).h_full().child(dock_view))
            }
        });
        let settings_modal = self.settings_open.then(|| {
            div()
                .id("settings-modal")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme::scrim_strong())
                .occlude()
                .capture_any_mouse_down(|ev, _, _| crate::clicks::record(ev))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_settings_open(false, cx);
                }))
                .child(
                    div()
                        .id("settings-titlebar")
                        .absolute()
                        .top_0()
                        .left_0()
                        .right(px(crate::topbar::controls_width(window)))
                        .h(px(52.))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .map(crate::topbar::window_drag_area),
                )
                .children(crate::topbar::window_buttons(window).map(|buttons| {
                    div()
                        .id("settings-window-buttons")
                        .absolute()
                        .top_0()
                        .right_0()
                        .h(px(crate::topbar::height() - 1.))
                        .flex()
                        .items_center()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(buttons)
                }))
                .child(
                    div()
                        .id("settings-window")
                        .relative()
                        .w(gpui::relative(if vw < theme::breakpoint::WIDE { 0.94 } else { 0.8 }))
                        .max_w(px(1180.))
                        .h(gpui::relative(0.88))
                        .rounded(theme::radius_md())
                        .bg(theme::bg())
                        .shadow(theme::popover_shadow())
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(AnyView::from(self.settings.clone()).cached(StyleRefinement::default().size_full()))
                        .child(
                            div().absolute().top_3().right_3().child(
                                crate::widgets::icon_button("close-settings", "x", cx.listener(|this, _, _, cx| {
                                    this.set_settings_open(false, cx);
                                }))
                                .tooltip(|_, cx| crate::widgets::Tooltip::view("Close (Esc)", cx)),
                            ),
                        ),
                )
        });

        div()
            .id("root")
            .capture_any_mouse_down(|ev, _, _| crate::clicks::record(ev))
            .child(crate::hover::commit_layer())
            .key_context("Root")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::go_back))
            .on_action(cx.listener(|this, _: &FocusNextStop, window, cx| {
                window.focus_next(cx);
                this.sidebar.update(cx, |s, cx| s.reveal_focus(window, cx));
            }))
            .on_action(cx.listener(|this, _: &FocusPrevStop, window, cx| {
                window.focus_prev(cx);
                this.sidebar.update(cx, |s, cx| s.reveal_focus(window, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                this.set_settings_open(true, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseSettings, window, cx| {
                if this.settings_open {
                    this.set_settings_open(false, cx);
                } else if !this.escape_page(window, cx) {
                    cx.propagate();
                }
            }))
            .capture_action(cx.listener(|this, _: &crate::player_view::ExitFullscreen, _, cx| {
                if this.settings_open {
                    this.set_settings_open(false, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &crate::widgets::input::Escape, _, cx| {
                if this.settings_open {
                    this.set_settings_open(false, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, window, cx| {
                if this.resizing_chat {
                    if !e.dragging() {
                        this.resizing_chat = false;
                        return;
                    }
                    let vp = window.viewport_size();
                    let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
                    let vertical = AppState::global(cx).read(cx).settings.layout.is_vertical(vw, vh);
                    if vertical {
                        let fullscreen = match this.route {
                            Route::Watch => this.watch.read(cx).fullscreen || this.watch.read(cx).theater,
                            Route::Tv => this.tv.read(cx).fullscreen || this.tv.read(cx).theater,
                            _ => false,
                        };
                        let body_h = vh - if fullscreen { 0. } else { crate::topbar::height() };
                        let max_chat = (body_h - PAGE_MIN_H - CHAT_GRIP).max(CHAT_MIN_H);
                        let height = f32::from(vp.height - e.position.y).clamp(CHAT_MIN_H, max_chat);
                        AppState::global(cx).update(cx, |s, cx| s.update_settings(cx, |st| st.chat.height = Some(height)));
                    } else {
                        let width = f32::from(vp.width - e.position.x).clamp(CHAT_MIN, 900.0);
                        AppState::global(cx).update(cx, |s, cx| s.update_settings(cx, |st| st.chat.width = width));
                    }
                }
            }))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.resizing_chat {
                    this.resizing_chat = false;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|_, _: &NextChatTab, _, cx| {
                crate::chat::dock::ChatDock::global(cx).update(cx, |d, cx| d.cycle(true, cx));
            }))
            .on_action(cx.listener(|_, _: &PrevChatTab, _, cx| {
                crate::chat::dock::ChatDock::global(cx).update(cx, |d, cx| d.cycle(false, cx));
            }))
            .on_action(cx.listener(|this, _: &TogglePalette, window, cx| {
                this.palette.update(cx, |p, cx| p.toggle(window, cx));
            }))
            .on_action(cx.listener(|this, _: &ToggleVertical, window, cx| {
                this.toggle_vertical(window, cx);
            }))
            .on_action(cx.listener(|this, _: &RestorePip, window, cx| {
                match this.route {
                    Route::Watch => this.watch.update(cx, |w, cx| w.exit_pip(cx)),
                    Route::Tv => this.tv.update(cx, |t, cx| t.exit_pip(cx)),
                    _ => {}
                }
                this.restore_player_focus(window, cx);
            }))
            .on_action(cx.listener(|_, _: &SearchChat, window, cx| {
                crate::chat::dock::ChatDock::global(cx).update(cx, |d, cx| d.search(window, cx));
            }))
            .when(self.route == Route::Watch, |d| crate::pages::watch::tabs::tab_actions(d, self.watch.clone()))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::bg())
            .text_color(theme::text())
            .font_family(theme::ui_font())
            .when(frog.active, |d| d.child(frog::under()))
            .when(!fullscreen, |d| {
                let bar = AnyView::from(self.topbar.clone());
                let h = px(crate::topbar::height());
                d.child(if frog::active() {
                    div().w_full().h(h).flex_none().child(bar).into_any_element()
                } else {
                    bar.cached(StyleRefinement::default().w_full().h(h)).into_any_element()
                })
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(!fullscreen && !layout.sidebar_hidden, |d| {
                        d.child(
                            AnyView::from(self.sidebar.clone())
                                .cached(StyleRefinement::default().h_full().w(px(sidebar_width)).flex_none()),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .when(vertical, |d| d.flex_col())
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .h_full()
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .when(!vertical, |d| d.h_full())
                                    .when(vertical, |d| d.w_full())
                                    .child(content)
                                    .children(covering)
                                    .child(gpui::canvas(|b, _, _| frog::set_page(b), |_, _, _, _| {}).absolute().inset_0())
                            )
                            .children(chat_panel),
                    ),
            )
            .when(theater && !window.is_fullscreen(), |d| {
                // This strip is window chrome: dragging it moves the window and
                // double-clicking maximizes it. In theater the top bar is gone,
                // so it is the only drag area — but the chat dock also starts at
                // the window's top edge, and an occluding strip over the dock
                // silently eats the top 26px of its tab bar (most of the + and
                // of the tabs). Stop at the dock so nothing visible is
                // unclickable.
                let chrome_room = theater_drag_right(chat_shown, vertical, chat_width);
                d.child(
                    div()
                        .id("theater-titlebar")
                        .absolute()
                        .top_0()
                        .left_0()
                        .right(px(chrome_room))
                        .h(px(26.))
                        .occlude()
                        .capture_any_mouse_down(|ev, _, _| crate::clicks::record(ev))
                        .on_mouse_move(cx.listener(|this, _: &gpui::MouseMoveEvent, window, cx| match this.route {
                            Route::Watch => this.watch.update(cx, |w, cx| w.poke_window_buttons(window, cx)),
                            Route::Tv => this.tv.update(cx, |t, cx| t.poke_window_buttons(window, cx)),
                            _ => {}
                        }))
                        .map(crate::topbar::window_drag_area),
                )
            })
            .children(left_strip)
            .when(frog.active, |d| d.child(frog::over()))
            .children(settings_modal)
            .child(crate::notify::Notifier::global(cx))
            .child(self.palette.clone())
            .child(crate::images::painted())
            .children(crate::topbar::resize_handles(window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_p_restores_pip_while_player_focus_keeps_toggling() {
        use crate::player_view::TogglePip;
        use gpui::{KeyBinding, KeyContext, Keymap, Keystroke};

        let keymap = Keymap::new(vec![
            KeyBinding::new("p", TogglePip, Some("Player && !TextInput")),
            KeyBinding::new("p", RestorePip, Some("Root && !TextInput")),
        ]);
        let p = [Keystroke::parse("p").unwrap()];
        let matched = |names: &[&str]| -> Vec<&'static str> {
            let contexts = names.iter().map(|name| KeyContext::parse(name).unwrap()).collect::<Vec<_>>();
            let (bindings, pending) = keymap.bindings_for_input(&p, &contexts);
            assert!(!pending);
            bindings
                .into_iter()
                .map(|binding| {
                    let action = binding.action();
                    if action.partial_eq(&RestorePip) {
                        "restore"
                    } else if action.partial_eq(&TogglePip) {
                        "toggle"
                    } else {
                        "other"
                    }
                })
                .collect()
        };
        assert_eq!(matched(&["Root"]), vec!["restore"]);
        assert_eq!(matched(&["Root", "Player"]).first(), Some(&"toggle"));
        assert_eq!(matched(&["Root", "Tv", "Player"]).first(), Some(&"toggle"));
        assert!(matched(&["Root", "TextInput"]).is_empty());
        assert!(matched(&["Root", "Pip", "TextInput"]).is_empty());
    }

    #[test]
    fn wide_windows_keep_the_list_and_the_saved_chat() {
        assert_eq!(columns(1416., true, false, Some(340.)), Columns { rail: false, squeezed: false, chat: 340. });
        assert_eq!(columns(1100., true, false, Some(340.)), Columns { rail: false, squeezed: false, chat: 340. });
        assert_eq!(columns(1100., true, true, Some(340.)), Columns { rail: true, squeezed: false, chat: 340. });
    }

    #[test]
    fn narrow_windows_fold_the_list_then_narrow_the_chat() {
        let c = columns(800., true, false, Some(340.));
        assert!(c.rail);
        assert_eq!(c.chat, 800. - 48. - PAGE_MIN - CHAT_GRIP);
        let c = columns(700., true, false, Some(340.));
        assert!(c.rail);
        assert_eq!(c.chat, CHAT_MIN.max(700. - 48. - PAGE_MIN - CHAT_GRIP));
        assert_eq!(columns(500., true, false, Some(340.)).chat, CHAT_MIN);
    }

    #[test]
    fn no_chat_panel_no_chat_width() {
        assert_eq!(columns(800., true, false, None), Columns { rail: false, squeezed: false, chat: 0. });
        assert_eq!(columns(600., true, false, None), Columns { rail: true, squeezed: true, chat: 0. });
    }

    #[test]
    fn the_theater_drag_strip_stops_at_the_chat_dock() {
        // In theater the top bar is gone and the dock starts at the window's top
        // edge. The strip is 26 tall and occludes; the dock's tab bar is 39 tall
        // with a 30px + button 4px in from those edges, so a strip that reached
        // the dock would leave only the button's bottom 8px clickable.
        for width in [800., 1100., 1416., 2200.] {
            let cols = columns(width, false, true, Some(340.));
            let dock_left = width - (cols.chat + CHAT_GRIP);
            assert_eq!(width - theater_drag_right(true, false, cols.chat), dock_left);
            // When vertical, chat is at the bottom so the top drag strip spans full width.
            assert_eq!(theater_drag_right(true, true, cols.chat), 0.);
        }
        assert_eq!(theater_drag_right(false, false, 340.), 0.);
    }

    #[test]
    fn narrow_windows_stack_chat_without_touching_the_saved_position() {
        let layout = crate::settings::LayoutSettings::default();
        assert_eq!(layout.chat_position, crate::settings::ChatPosition::Side);
        assert!(!layout.is_vertical(900., 700.));
        assert!(!layout.is_vertical(chat_below_width(), 700.));
        assert!(layout.is_vertical(chat_below_width() - 0.5, 700.));
        assert!(layout.is_vertical(440., 760.));
        assert_eq!(layout.chat_position, crate::settings::ChatPosition::Side);
    }

    #[test]
    fn page_fade_settles_quickly_and_carries_from_where_it_is() {
        let now = Instant::now();
        let fade = PageFade { from: 0., start: now, ms: PAGE_FADE_MS };
        assert!(PAGE_FADE_MS < 200.);
        assert!(!fade.done(now + std::time::Duration::from_millis(40)));
        let early = fade.alpha(now + std::time::Duration::from_millis(80));
        assert!(early >= 0.85, "80ms into the fade should already be mostly visible ({early})");
        assert!(fade.done(now + std::time::Duration::from_millis(160)));
        assert_eq!(fade.alpha(now + std::time::Duration::from_millis(160)), 1.);
        let carried = PageFade { from: early, start: now, ms: PAGE_FADE_MS };
        assert!(carried.alpha(now) >= early);
    }

    #[test]
    fn vertical_chat_height_fits_video_and_clamps_saved() {
        // Half of a 1440x900 laptop screen in theater: 720px wide => 405px 16:9 video, rest for chat.
        assert_eq!(vertical_chat_height(875., 720., None, true, true), 875. - CHAT_GRIP - 405.);
        // Half of a 1080p monitor (960x1040) in theater: 960px wide => 540px video, 496px chat.
        assert_eq!(vertical_chat_height(1040., 960., None, true, true), 1040. - CHAT_GRIP - 540.);
        // Portrait 1080x1920 monitor in normal Watch: 1032px wide => 580.5px video + 163px chrome.
        let portrait = vertical_chat_height(1839., 1032., None, true, false);
        assert!((portrait - (1839. - CHAT_GRIP - (1032. * 9. / 16. + 163.))).abs() < 0.01);
        // Saved height is respected and clamped so neither pane collapses.
        assert_eq!(vertical_chat_height(900., 720., Some(400.), true, false), 400.);
        assert_eq!(vertical_chat_height(900., 720., Some(50.), true, false), CHAT_MIN_H);
        assert_eq!(vertical_chat_height(900., 720., Some(850.), true, false), 900. - PAGE_MIN_H - CHAT_GRIP);
    }
}
