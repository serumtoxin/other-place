pub mod tabs;

use gpui::{
    AnyElement, AnyView, AppContext, AsyncApp, Context, Entity, EventEmitter, Focusable, InteractiveElement,
    IntoElement, MouseButton, MouseMoveEvent, ParentElement, Render, StatefulInteractiveElement,
    StyleRefinement, Styled, Subscription, WeakEntity, Window, div, prelude::*, px,
};
use twitch::gql::{Profile, SocialLink, StreamCard};

use crate::chat::dock::ChatDock;
use crate::nav::{self, NavRequest};
use crate::player_view::{PlayerEvent, PlayerView, WatchInfo};
use crate::runtime;
use crate::settings::MultistreamLayout;
use crate::state::AppState;
use crate::theme;
use crate::userdata::HistoryKind;
use crate::widgets::channel_search::{self, ChannelSearch};
use crate::widgets::input::{InputEvent, TextInput, text_field};
use crate::widgets::{self, Tooltip};

#[derive(Clone, Debug, PartialEq)]
pub enum WatchEvent {
    FullscreenChanged(bool),
    TheaterChanged(bool),
    PipClosed,
    ReturnFromPip,
    TabsChanged,
    Closed,
}

#[derive(Clone, Copy)]
struct OverlayDrag {
    resize: bool,
    start: gpui::Point<gpui::Pixels>,
    rect: [f32; 4],
}

const OVERLAY_HIDE_DELAY: std::time::Duration = std::time::Duration::from_millis(1200);

const MAX_STREAMS: usize = 6;

struct Slot {
    player: Entity<PlayerView>,
    stream: Option<StreamCard>,
    channel: Option<Profile>,
    links: Vec<SocialLink>,
    metadata: Option<gpui::Task<()>>,
    _subs: Vec<Subscription>,
}

#[derive(Clone)]
struct Parked {
    info: WatchInfo,
    stream: Option<StreamCard>,
    channel: Option<Profile>,
    links: Vec<SocialLink>,
}

#[derive(Clone)]
struct Tab {
    streams: Vec<Parked>,
    active: usize,
    spotlight: bool,
    main: bool,
    split: MultistreamLayout,
}

impl Tab {
    fn one(stream: Parked) -> Self {
        Self { streams: vec![stream], active: 0, spotlight: false, main: false, split: MultistreamLayout::default() }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum AddTo {
    Grid,
    NewTab,
}

#[derive(Clone, Copy, PartialEq)]
enum TileKind {
    Grid,
    Front,
    Small,
}

#[derive(Clone)]
struct DraggedTile {
    ix: usize,
    name: String,
    thumb: String,
    offset: gpui::Point<gpui::Pixels>,
}

impl Render for DraggedTile {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        const W: f32 = 208.;
        const H: f32 = W * 9. / 16.;
        let card = div()
            .relative()
            .left(self.offset.x - px(W / 2.))
            .top(self.offset.y - px(H / 2.))
            .w(px(W))
            .h(px(H))
            .overflow_hidden()
            .rounded(theme::radius_sm())
            .border_2()
            .border_color(theme::accent())
            .bg(gpui::black())
            .shadow_lg()
            .opacity(0.94)
            .when(!self.thumb.is_empty(), |d| {
                d.child(crate::images::img(self.thumb.clone()).absolute().inset_0().size_full().object_fit(gpui::ObjectFit::Cover))
            })
            .child(
                div()
                    .absolute()
                    .left_1p5()
                    .bottom_1p5()
                    .max_w(gpui::relative(0.85))
                    .px_1p5()
                    .py_0p5()
                    .rounded(theme::radius_sm())
                    .bg(theme::accent())
                    .font_family(theme::mono_font())
                    .text_size(px(11.))
                    .text_color(theme::on_accent())
                    .child(widgets::fit_quiet(self.name.clone())),
            );
        div().child(card)
    }
}

pub struct WatchPage {
    slots: Vec<Slot>,
    active: usize,
    spotlight: bool,
    split: MultistreamLayout,
    main: bool,
    dragged_tile: std::rc::Rc<std::cell::Cell<Option<usize>>>,
    tabs: Vec<Tab>,
    tab: usize,
    parked: Option<Tab>,
    closed: Vec<Tab>,
    tab_menu: Option<(usize, gpui::Point<gpui::Pixels>)>,
    strip_hovered: bool,
    _hidden_refresh: Option<gpui::Task<()>>,
    adding: Option<(Entity<TextInput>, Subscription, AddTo)>,
    add_search: ChannelSearch,
    about_open: bool,
    pub fullscreen: bool,
    pub theater: bool,
    buttons_hidden: bool,
    hide_buttons: Option<gpui::Task<()>>,
    fullscreen_changed_at: Option<std::time::Instant>,
    overlay_theater: bool,
    overlay_fullscreen: bool,
    pip: Option<(gpui::WindowHandle<super::pip::PipView>, Entity<PlayerView>)>,
    overlay_drag: Option<OverlayDrag>,
    overlay_hovered: bool,
    overlay_left_at: Option<std::time::Instant>,
    overlay_hide: Option<gpui::Task<()>>,
    video_bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    app_state: Entity<AppState>,
    chat_mode: (bool, bool),
    _subs: Vec<Subscription>,
}

impl EventEmitter<WatchEvent> for WatchPage {}

impl WatchPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let app_state = AppState::global(cx);
        let mut this = Self {
            slots: Vec::new(),
            active: 0,
            spotlight: false,
            split: MultistreamLayout::default(),
            main: false,
            dragged_tile: Default::default(),
            tabs: Vec::new(),
            tab: 0,
            parked: None,
            closed: Vec::new(),
            tab_menu: None,
            strip_hovered: false,
            _hidden_refresh: None,
            adding: None,
            add_search: ChannelSearch::default(),
            about_open: false,
            fullscreen: false,
            theater: false,
            fullscreen_changed_at: None,
            buttons_hidden: false,
            hide_buttons: None,
            overlay_theater: false,
            overlay_fullscreen: false,
            pip: None,
            overlay_drag: None,
            overlay_hovered: false,
            overlay_left_at: None,
            overlay_hide: None,
            video_bounds: Default::default(),
            app_state: app_state.clone(),
            chat_mode: (true, false),
            _subs: vec![cx.observe_in(&app_state, window, |this: &mut WatchPage, state, window, cx| {
                let c = &state.read(cx).settings.chat;
                let mode = (c.follow_focused_stream, c.combine_multistream_chat);
                if mode != this.chat_mode && this.slots.len() > 1 {
                    this.update_chat(window, cx);
                }
                cx.notify();
            })],
        };
        let slot = this.new_slot(window, cx);
        this.slots.push(slot);
        this.restore_tabs(cx);
        this._hidden_refresh = Some(Self::refresh_hidden_tabs(cx));
        this
    }

    fn new_slot(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Slot {
        let player = cx.new(PlayerView::new);
        let subs = vec![cx.subscribe_in(&player, window, |this: &mut WatchPage, from, ev: &PlayerEvent, window, cx| match ev {
            PlayerEvent::ToggleFullscreen if this.is_pip(from) => this.exit_pip(cx),
            PlayerEvent::ToggleFullscreen => this.set_fullscreen(!this.fullscreen, window, cx),
            PlayerEvent::ExitFullscreen => {
                if this.fullscreen {
                    this.set_fullscreen(false, window, cx)
                } else if this.theater {
                    this.toggle_theater(cx)
                }
            }
            PlayerEvent::ToggleTheater => this.toggle_theater(cx),
            PlayerEvent::TogglePip => this.toggle_pip(window, cx),
            PlayerEvent::ToggleOverlayChat => this.toggle_overlay_chat(cx),
        })];
        Slot { player, stream: None, channel: None, links: Vec::new(), metadata: None, _subs: subs }
    }

    fn toggle_overlay_chat(&mut self, cx: &mut Context<Self>) {
        if self.fullscreen {
            self.overlay_fullscreen = !self.overlay_fullscreen;
        } else if self.theater {
            self.overlay_theater = !self.overlay_theater;
        } else {
            return;
        }
        self.sync_players(cx);
        cx.notify();
    }

    pub fn hides_chat_panel(&self, cx: &gpui::App) -> bool {
        let chat_visible = self.app_state.read(cx).settings.layout.chat_visible;
        self.fullscreen || (self.theater && self.overlay_theater && chat_visible)
    }

    pub fn poke_window_buttons(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.buttons_hidden {
            crate::mac::set_window_buttons_hidden(window, false);
            self.buttons_hidden = false;
        }
        self.hide_buttons = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(2)).await;
            this.update_in(cx, |this, window, _| {
                if this.theater && !this.fullscreen {
                    crate::mac::set_window_buttons_hidden(window, true);
                    this.buttons_hidden = true;
                }
            })
            .ok();
        }));
    }

    pub fn toggle_theater(&mut self, cx: &mut Context<Self>) {
        self.theater = !self.theater;
        if self.theater {
            self.overlay_theater = self.app_state.read(cx).settings.layout.overlay_chat_theater;
        }
        self.sync_players(cx);
        cx.emit(WatchEvent::TheaterChanged(self.theater));
        cx.notify();
    }

    pub fn in_pip(&self) -> bool {
        self.pip.is_some()
    }

    fn toggle_pip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pip.is_some() {
            self.exit_pip(cx);
            return;
        }
        if self.fullscreen {
            self.set_fullscreen(false, window, cx);
        }
        let player = self.slots[self.active.min(self.slots.len() - 1)].player.clone();
        if player.read(cx).info().is_none() {
            return;
        }
        let opening = super::pip::open(player.clone(), super::pip::PipOwner::Watch(cx.entity().downgrade()), window, cx);
        cx.spawn(async move |this, cx| {
            if let Ok(handle) = opening.await {
                let _ = this.update(cx, |this, cx| {
                    this.pip = Some((handle, player));
                    this.sync_players(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn exit_pip(&mut self, cx: &mut Context<Self>) {
        if let Some((handle, _)) = self.pip.take() {
            cx.defer(move |cx| {
                handle.update(cx, |_, window, _| window.remove_window()).ok();
            });
            self.sync_players(cx);
            cx.emit(WatchEvent::ReturnFromPip);
            cx.notify();
        }
    }

    pub fn pip_closed(&mut self, cx: &mut Context<Self>) {
        if self.pip.take().is_some() {
            self.sync_players(cx);
            cx.emit(WatchEvent::PipClosed);
            cx.notify();
        }
    }

    fn primary(&self) -> &Entity<PlayerView> {
        &self.slots[0].player
    }

    fn sync_players(&mut self, cx: &mut Context<Self>) {
        let single = self.slots.len() == 1;
        self.spotlight &= !single;
        let console = single && !self.fullscreen;
        let pip = self.pip.as_ref().map(|(_, p)| p.clone());
        let overlay = if self.fullscreen {
            Some(self.overlay_fullscreen)
        } else if self.theater {
            Some(self.overlay_theater)
        } else {
            None
        };
        for (i, slot) in self.slots.iter().enumerate() {
            let in_pip = pip.as_ref() == Some(&slot.player);
            let theater = self.theater;
            slot.player.update(cx, |p, cx| {
                p.console = console && !in_pip;
                p.set_console_overlay(theater, cx);
                p.in_pip = in_pip;
                p.overlay_chat = overlay;
                p.persist_settings = single || i == 0;
                p.compact = !single || in_pip;
                cx.notify();
            });
        }
    }

    pub fn add_stream(&mut self, login: &str, window: &mut Window, cx: &mut Context<Self>) {
        let login = login.trim().trim_start_matches('#').to_lowercase();
        if login.is_empty() || self.slots.len() >= MAX_STREAMS {
            return;
        }
        if let Some(i) = self.slots.iter().position(|s| s.player.read(cx).info().is_some_and(|i| i.channel_login.eq_ignore_ascii_case(&login))) {
            self.focus_stream(i, window, cx);
            return;
        }
        self.add_parked(Parked::live(&login), window, cx);
        self.tabs_changed(cx);
    }

    pub fn remove_stream(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.slots.len() <= 1 || ix >= self.slots.len() {
            return;
        }
        let slot = self.slots.remove(ix);
        slot.player.update(cx, |p, cx| p.stop(cx));
        let had_focus = self.active == ix;
        let fix = |i: usize| if i > ix { i - 1 } else { i.min(self.slots.len() - 1) };
        self.active = fix(self.active);
        if had_focus {
            self.focus_stream(self.active, window, cx);
        }
        self.sync_players(cx);
        self.update_chat(window, cx);
        self.tabs_changed(cx);
    }

    fn update_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let c = &self.app_state.read(cx).settings.chat;
        let (follow, combine) = (c.follow_focused_stream, c.combine_multistream_chat);
        self.chat_mode = (follow, combine);
        if combine && self.slots.len() > 1 {
            let (logins, names): (Vec<String>, Vec<String>) = self
                .slots
                .iter()
                .filter_map(|s| s.player.read(cx).info().filter(|i| i.kind == HistoryKind::Stream))
                .map(|i| (i.channel_login.to_lowercase(), if i.channel_name.is_empty() { i.channel_login.clone() } else { i.channel_name.clone() }))
                .unzip();
            if logins.len() > 1 {
                let label = names.join(" + ");
                ChatDock::global(cx).update(cx, |d, cx| d.set_watching_combined(&logins, label, window, cx));
                return;
            }
        }
        let slot = &self.slots[if follow { self.active.min(self.slots.len() - 1) } else { 0 }];
        let info = slot.player.read(cx).info().cloned();
        let player = slot.player.read(cx).player();
        ChatDock::global(cx).update(cx, |d, cx| d.set_watching(info.as_ref(), Some(player), window, cx));
    }

    fn toggle_combined_chat(&mut self, cx: &mut Context<Self>) {
        self.app_state.update(cx, |s, cx| s.update_settings(cx, |st| st.chat.combine_multistream_chat = !st.chat.combine_multistream_chat));
    }

    pub fn focus_stream(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.slots.len() {
            return;
        }
        let changed = self.active != ix;
        self.active = ix;
        if changed {
            self.update_chat(window, cx);
        }
        if self.slots.len() > 1 && changed {
            for (i, slot) in self.slots.iter().enumerate() {
                slot.player.read(cx).player().set_muted(i != ix);
            }
            self.save_tabs(cx);
        }
        cx.notify();
    }

    fn set_spotlight(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = ix {
            self.focus_stream(ix, window, cx);
        }
        self.spotlight = ix.is_some() && self.slots.len() > 1;
        self.tabs_changed(cx);
    }

    /// Switch between side by side and stacked (top/bottom) tiles, remembering the choice per tab.
    pub(super) fn toggle_split(&mut self, cx: &mut Context<Self>) {
        self.split = self.split.flipped();
        self.tabs_changed(cx);
    }

    fn drop_tile(&mut self, from: usize, onto: usize, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.slots.len();
        if from == onto || from >= n || onto >= n {
            return;
        }
        if self.spotlight && (from == self.active || onto == self.active) {
            self.focus_stream(if from == self.active { onto } else { from }, window, cx);
            return;
        }
        self.slots.swap(from, onto);
        if self.active == from {
            self.active = onto;
        } else if self.active == onto {
            self.active = from;
        }
        self.tabs_changed(cx);
    }

    fn toggle_add(&mut self, to: AddTo, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.adding.take().map(|(_, _, t)| t);
        if was == Some(to) || crate::clicks::just_dismissed(add_key(to)) {
            self.add_search.clear();
            cx.notify();
            return;
        }
        let input = cx.new(|cx| TextInput::new("Channel name", cx));
        self.add_search.clear();
        let sub = cx.subscribe_in(&input, window, move |this: &mut WatchPage, input, ev: &InputEvent, window, cx| match ev {
            InputEvent::Changed => {
                let query = input.read(cx).text().to_string();
                this.add_search.query(&query, cx, |this, results| this.add_search.set_results(results));
                cx.notify();
            }
            InputEvent::Down => {
                if this.add_search.next() {
                    cx.notify();
                }
            }
            InputEvent::Up => {
                if this.add_search.prev() {
                    cx.notify();
                }
            }
            InputEvent::Submit => {
                let text = input.read(cx).text().to_string();
                let login = this.add_search.pick(&text).unwrap_or_default();
                this.adding = None;
                this.add_search.clear();
                if !login.is_empty() {
                    this.add_to(to, &login, window, cx);
                } else {
                    cx.notify();
                }
            }
            InputEvent::Escape => {
                this.adding = None;
                this.add_search.clear();
                cx.notify();
            }
            _ => {}
        });
        let fh = input.focus_handle(cx);
        window.focus(&fh, cx);
        self.adding = Some((input, sub, to));
        cx.notify();
    }

    fn add_to(&mut self, to: AddTo, login: &str, window: &mut Window, cx: &mut Context<Self>) {
        match to {
            AddTo::Grid => self.add_stream(login, window, cx),
            AddTo::NewTab => {
                let login = login.trim().trim_start_matches('#').to_lowercase();
                if !login.is_empty() {
                    self.open_in_new_tab(WatchInfo::live(&login), window, cx);
                }
            }
        }
    }

    pub fn set_fullscreen(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.fullscreen == on {
            return;
        }
        if self.fullscreen_changed_at.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(900)) {
            return;
        }
        self.fullscreen_changed_at = Some(std::time::Instant::now());
        self.fullscreen = on;
        if on {
            self.overlay_fullscreen = self.app_state.read(cx).settings.layout.overlay_chat_fullscreen;
        }
        self.sync_players(cx);
        if window.is_fullscreen() != on {
            window.toggle_fullscreen();
        }
        cx.emit(WatchEvent::FullscreenChanged(on));
        cx.notify();
    }

    pub fn open(&mut self, info: WatchInfo, window: &mut Window, cx: &mut Context<Self>) {
        self.show_main_tab(cx);
        self.open_here(info, true, window, cx);
    }

    fn open_here(&mut self, info: WatchInfo, main: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.main = main;
        if let Some((handle, _)) = self.pip.take() {
            handle.update(cx, |_, window, _| window.remove_window()).ok();
        }
        while self.slots.len() > 1 {
            let slot = self.slots.pop().unwrap();
            slot.player.update(cx, |p, cx| p.stop(cx));
        }
        self.active = 0;
        self.adding = None;
        self.add_search.clear();
        self.parked = None;
        let channel = info.channel_login.to_lowercase();
        let source_live = info.kind == HistoryKind::Stream;
        if self.slots[0].player.read(cx).info().is_none_or(|i| i.channel_login.to_lowercase() != channel) {
            self.slots[0].channel = None;
            self.slots[0].links.clear();
        }
        self.slots[0].stream = None;
        self.sync_players(cx);
        let player = self.primary().clone();
        player.update(cx, |p, cx| {
            p.open(info.clone(), cx);
            let muted = p_muted_default(cx);
            p.set_muted(muted, cx);
        });
        ChatDock::global(cx).update(cx, |d, _| d.jump_to_playing());
        self.update_chat(window, cx);
        let fh = player.read(cx).focus_handle(cx);
        window.focus(&fh, cx);
        self.load_metadata(player, channel, source_live, cx);
        self.tabs_changed(cx);
    }

    fn load_metadata(&mut self, player: Entity<PlayerView>, login: String, is_live: bool, cx: &mut Context<Self>) {
        self.load_links(player.clone(), login.clone(), cx);
        let refresh = player.clone();
        let task = cx.spawn(async move |this: WeakEntity<WatchPage>, cx: &mut AsyncApp| loop {
            let l = login.clone();
            let result = runtime::spawn(async move { twitch::gql::stream_info(&runtime::http(), &l).await }).await;
            let still_here = this
                .update(cx, |this, cx| {
                    let Some(ix) = this.slots.iter().position(|s| s.player == player) else { return false };
                    let current = player.read(cx).info().map(|i| i.channel_login.to_lowercase());
                    if current.as_deref() != Some(login.as_str()) {
                        return false;
                    }
                    if let Ok((profile, stream)) = result {
                        if let Some(s) = stream.as_ref().filter(|_| is_live) {
                            let (title, game, thumb) = (s.title.clone(), s.game.clone(), s.thumbnail.clone());
                            let id = profile.as_ref().map(|p| p.id.clone());
                            player.update(cx, |p, cx| {
                                p.update_info(
                                    |i| {
                                        i.title = title;
                                        i.game = game;
                                        i.channel_id = id.or(i.channel_id.take());
                                        if i.thumbnail.is_empty() {
                                            i.thumbnail = thumb;
                                        }
                                    },
                                    cx,
                                )
                            });
                        }
                        if let Some(p) = profile.as_ref() {
                            let name = p.display_name.clone();
                            let dock = ChatDock::global(cx);
                            dock.update(cx, |d, cx| d.set_watching_name(&login, &name, cx));
                            player.update(cx, |pv, cx| pv.update_info(|i| i.channel_name = name, cx));
                        }
                        if let Some(info) = player.read(cx).info().cloned() {
                            let avatar_thumb = profile.as_ref().map(|p| p.avatar.clone()).unwrap_or_default();
                            this.app_state.update(cx, |st, cx| {
                                let position = st.history.position(info.kind, &info.id).unwrap_or(info.start);
                                st.record_history(
                                    crate::userdata::HistoryEntry {
                                        kind: info.kind,
                                        id: info.id.clone(),
                                        channel_login: info.channel_login.clone(),
                                        channel_name: info.channel_name.clone(),
                                        title: info.title.clone(),
                                        thumbnail: if info.thumbnail.is_empty() { avatar_thumb } else { info.thumbnail.clone() },
                                        game: info.game.clone(),
                                        watched_at: chrono::Utc::now().timestamp(),
                                        position,
                                        duration: None,
                                        watched_until: None,
                                    },
                                    cx,
                                )
                            });
                        }
                        this.slots[ix].stream = stream.filter(|_| is_live);
                        this.slots[ix].channel = profile;
                        cx.notify();
                    }
                    true
                })
                .unwrap_or(false);
            if !still_here || !is_live {
                break;
            }
            cx.background_executor().timer(std::time::Duration::from_secs(60)).await;
        });
        if let Some(slot) = self.slots.iter_mut().find(|s| s.player == refresh) {
            slot.metadata = Some(task);
        }
    }

    fn load_links(&mut self, player: Entity<PlayerView>, login: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<WatchPage>, cx: &mut AsyncApp| {
            let l = login.clone();
            let Ok(links) = runtime::spawn(async move { twitch::gql::social_links(&runtime::http(), &l).await }).await else { return };
            this.update(cx, |this, cx| {
                let current = player.read(cx).info().map(|i| i.channel_login.to_lowercase());
                if let Some(slot) = this.slots.iter_mut().find(|s| s.player == player).filter(|_| current.as_deref() == Some(login.as_str())) {
                    slot.links = links;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_fullscreen(false, window, cx);
        if let Some((handle, _)) = self.pip.take() {
            handle.update(cx, |_, window, _| window.remove_window()).ok();
        }
        self.theater = false;
        if let Some(tab) = self.park_shown(cx) {
            self.parked = Some(tab);
        }
        ChatDock::global(cx).update(cx, |d, cx| d.player_stopped(cx));
        self.adding = None;
        self.add_search.clear();
        self.sync_players(cx);
        self.save_tabs(cx);
        cx.emit(WatchEvent::TabsChanged);
        cx.notify();
    }
}

impl Render for WatchPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.theater && !self.buttons_hidden && self.hide_buttons.is_none() {
            self.poke_window_buttons(window, cx);
        } else if !self.theater && (self.buttons_hidden || self.hide_buttons.is_some()) {
            self.hide_buttons = None;
            if self.buttons_hidden {
                crate::mac::set_window_buttons_hidden(window, false);
                self.buttons_hidden = false;
            }
        }
        let settling = self.fullscreen_changed_at.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(1500));
        if self.fullscreen && !window.is_fullscreen() && !settling {
            self.fullscreen = false;
            cx.emit(WatchEvent::FullscreenChanged(false));
        }
        let settings = self.app_state.read(cx).settings.clone();
        let overlay = settings.layout.chat_visible
            && ((self.fullscreen && self.overlay_fullscreen) || (self.theater && !self.fullscreen && self.overlay_theater));
        let dock = ChatDock::global(cx);
        let typing = dock.read(cx).current_chat(cx).is_some_and(|c| c.focus_handle(cx).contains_focused(window, cx));
        let resting = self.overlay_left_at.is_none_or(|t| t.elapsed() >= OVERLAY_HIDE_DELAY);
        let bare = overlay && !self.overlay_hovered && resting && !typing && self.overlay_drag.is_none();
        let backdrop = theme::set_chat_backdrop(if overlay { settings.layout.overlay_opacity.clamp(0.05, 1.0) } else { 1.0 });
        if theme::set_chat_chrome_hidden(bare) | backdrop {
            cx.defer(move |cx| dock.update(cx, |d, cx| d.refresh_chats(cx)));
        }
        self.active = self.active.min(self.slots.len() - 1);
        let (grid_popover, tab_popover) = match self.render_add_popover(window, cx) {
            Some((AddTo::Grid, p)) => (Some(p), None),
            Some((AddTo::NewTab, p)) => (None, Some(p)),
            None => (None, None),
        };
        let floating = self.fullscreen || self.theater;
        let strip_up = !floating
            || self.strip_hovered
            || self.tab_menu.is_some()
            || tab_popover.is_some()
            || grid_popover.is_some()
            || self.slots.iter().any(|s| s.player.read(cx).controls_shown());
        let (strip_grid_popover, info_grid_popover) = if floating { (grid_popover, None) } else { (None, grid_popover) };
        let tab_strip = strip_up.then(|| self.render_tab_strip(tab_popover, strip_grid_popover, floating, cx));
        let (strip_above, strip_over) = if floating { (None, tab_strip) } else { (tab_strip, None) };
        let strip_top = if self.fullscreen { 8. } else { 4. };
        let (room_left, room_right) = if self.fullscreen { (0., 0.) } else { crate::topbar::buttons_room(window) };
        let active = &self.slots[self.active];
        let info = active.player.read(cx).info().cloned();
        let can_add = self.slots.len() < MAX_STREAMS;
        let multi = self.slots.len() > 1;
        let combined = settings.chat.combine_multistream_chat;

        let info_bar = info.clone().filter(|_| !self.fullscreen && !self.theater).map(|info| {
            let avatar = active.channel.as_ref().map(|u| u.avatar.clone()).unwrap_or_default();
            let followers = active.channel.as_ref().map(|u| u.followers);
            let partner = active.channel.as_ref().is_some_and(|u| u.partner);
            let login = info.channel_login.clone();
            let following = {
                let id = active.channel.as_ref().map(|u| u.id.as_str()).or(info.channel_id.as_deref());
                AppState::global(cx).read(cx).follows.iter().any(|f| Some(f.broadcaster_id.as_str()) == id || f.broadcaster_login.eq_ignore_ascii_case(&login))
            };
            let stream = active.stream.clone();
            let is_live = info.kind == HistoryKind::Stream;
            let game = stream.as_ref().map(|s| s.game.clone()).unwrap_or_else(|| info.game.clone());
            let tags = stream.as_ref().map(|s| s.tags.clone()).unwrap_or_default();
            let about_open = self.about_open;
            let kind_label = match info.kind {
                HistoryKind::Stream => None,
                HistoryKind::Vod => Some("Past broadcast"),
                HistoryKind::Clip => Some("Clip"),
            };
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap_x_4()
                .gap_y_2()
                .px_4()
                .py_3()
                .flex_none()
                .bg(theme::surface())
                .border_t_1()
                .border_color(theme::border())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_4()
                        .flex_1()
                        .min_w(px(240.))
                        .child(
                            div()
                                .id("channel-avatar")
                                .flex_none()
                                .cursor_pointer()
                                .child(widgets::live_avatar(avatar, px(52.), is_live && stream.is_some()))
                                .on_click({
                                    let login = login.clone();
                                    move |_, _, cx| nav::navigate(cx, NavRequest::Profile(login.clone()))
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .id("channel-name")
                                                .cursor_pointer()
                                                .child(widgets::display_name(&info.channel_name, 14.).text_color(theme::text()))
                                                .hover(|s| s.opacity(0.8))
                                                .on_click({
                                                    let login = login.clone();
                                                    move |_, _, cx| nav::navigate(cx, NavRequest::Profile(login.clone()))
                                                }),
                                        )
                                        .when(partner, |d| d.child(widgets::verified(14.).id("partner-check").tooltip(|_, cx| Tooltip::view("Twitch partner", cx))))
                                        .when(following, |d| d.child(widgets::following_badge().id("following-badge").tooltip(|_, cx| Tooltip::view("You follow this channel", cx))))
                                        .when_some(kind_label, |d, k| d.child(widgets::pill(k, theme::surface_3(), theme::text_muted()))),
                                )
                                .child(widgets::fit_text("info-title", info.title.clone(), 1).text_sm().text_color(theme::text()))
                                .when(!game.is_empty() || !tags.is_empty(), |d| {
                                    let g = game.clone();
                                    d.child(
                                        div()
                                            .flex()
                                            .gap_1()
                                            .h(px(20.))
                                            .overflow_hidden()
                                            .when(!game.is_empty(), |d| {
                                                d.child(
                                                    div()
                                                        .id("game-chip")
                                                        .flex_none()
                                                        .cursor_pointer()
                                                        .child(widgets::link_chip(game.clone()))
                                                        .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Category(g.clone()))),
                                                )
                                            })
                                            .children(tags.iter().map(|t| widgets::chip(t.clone()).flex_none())),
                                    )
                                }),
                        )
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .min_w_0()
                        .items_center()
                        .gap_x_4()
                        .gap_y_2()
                        .when(stream.is_some() || followers.is_some(), |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .h(px(40.))
                                    .when_some(stream.as_ref(), |d, s| {
                                        d.child(widgets::figure("watching", widgets::format_count(s.viewers), Some(theme::live()), false))
                                            .child(widgets::figure("live for", widgets::uptime(&s.started_at), None, true))
                                    })
                                    .when_some(followers, |d, f| {
                                        d.child(widgets::figure("followers", widgets::format_count(f), None, stream.is_some()))
                                    }),
                            )
                        })
                        .child(
                            div()
                                .relative()
                                .child(
                                    widgets::icon_button("add-stream", "grid", cx.listener(|this, _, window, cx| this.toggle_add(AddTo::Grid, window, cx)))
                                        .when(!can_add, |b| b.opacity(0.4))
                                        .tooltip(move |_, cx| Tooltip::view(if can_add { "Add another stream to this tab" } else { "Up to 6 streams per tab" }, cx)),
                                )
                                .children(info_grid_popover),
                        )
                        .when(multi, |d| {
                            // The icon previews the layout the click switches to.
                            let (icon_name, tip) = match self.split.flipped() {
                                MultistreamLayout::Stacked => ("rows", "Stack the streams: one above the other"),
                                MultistreamLayout::SideBySide => ("columns", "Put the streams side by side"),
                            };
                            d.when(!self.spotlight, |d| {
                                d.child(
                                    widgets::icon_button("split-tiles", icon_name, cx.listener(|this, _, _, cx| this.toggle_split(cx)))
                                        .tooltip(move |_, cx| Tooltip::view(tip, cx)),
                                )
                            })
                            .child(
                                widgets::icon_button_tinted("combine-chats", "message", if combined { theme::accent_ink() } else { theme::text() }, cx.listener(|this, _, _, cx| this.toggle_combined_chat(cx)))
                                    .tooltip(move |_, cx| Tooltip::view(if combined { "Chats combined: click for only the chat of the stream you hear" } else { "Combine these streams' chats into one" }, cx)),
                            )
                        })
                        .child(crate::notify::bell("watch-bell", &login, &info.channel_name, cx))
                        .child(
                            widgets::button(
                                "about-toggle",
                                "About",
                                if about_open { widgets::ButtonStyle::Primary } else { widgets::ButtonStyle::Secondary },
                                cx.listener(|this, _, _, cx| {
                                    this.about_open = !this.about_open;
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            widgets::icon_button("toggle-chat", "layout", |_, _, cx| nav::navigate(cx, NavRequest::ToggleChat))
                            .tooltip(|_, cx| Tooltip::view("Toggle chat", cx)),
                        )
                )
        });

        let about = (self.about_open && info_bar.is_some()).then(|| {
            let bio = match &active.channel {
                None => "Loading…".to_string(),
                Some(c) if c.description.trim().is_empty() => "No bio.".to_string(),
                Some(c) => c.description.trim().to_string(),
            };
            div()
                .id("watch-about")
                .flex()
                .flex_col()
                .gap_3()
                .px_4()
                .py_3()
                .flex_none()
                .max_h(px(240.))
                .overflow_y_scroll()
                .bg(theme::surface())
                .border_t_1()
                .border_color(theme::border())
                .child(widgets::section_title("About"))
                .child(div().max_w(px(760.)).text_sm().text_color(theme::text()).child(bio))
                .when(!active.links.is_empty(), |d| d.child(super::cards::social_links("watch-link", &active.links)))
        });

        div()
            .id("watch-page")
            .size_full()
            .flex()
            .bg(theme::bg())
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, cx| {
                if this.theater {
                    this.poke_window_buttons(window, cx);
                }
                if let Some(drag) = this.overlay_drag {
                    if !e.dragging() {
                        this.overlay_drag = None;
                        return;
                    }
                    let b = this.video_bounds.get();
                    let (bw, bh) = (f32::from(b.size.width).max(1.), f32::from(b.size.height).max(1.));
                    let dx = f32::from(e.position.x - drag.start.x) / bw;
                    let dy = f32::from(e.position.y - drag.start.y) / bh;
                    let [x, y, w, h] = drag.rect;
                    let rect = if drag.resize {
                        [x, y, (w + dx).clamp(0.12, 1.0 - x), (h + dy).clamp(0.15, 1.0 - y)]
                    } else {
                        [(x + dx).clamp(0.0, 1.0 - w), (y + dy).clamp(0.0, 1.0 - h), w, h]
                    };
                    this.app_state.update(cx, |s, cx| s.update_settings(cx, |st| st.layout.overlay_rect = rect));
                    return;
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.overlay_drag = None;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .children(strip_above)
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(self.render_grid(if strip_over.is_some() { strip_top + 36. } else { 0. }, cx))
                            .child({
                                let cell = self.video_bounds.clone();
                                gpui::canvas(move |b, _, _| cell.set(b), |_, _, _, _| {}).absolute().size_full()
                            })
                            .children(overlay.then(|| self.render_overlay_chat(&settings, bare, cx)))
                            .children(strip_over.map(|s| {
                                div()
                                    .absolute()
                                    .top(px(strip_top))
                                    .left(px(room_left + 8.))
                                    .right(px(room_right + 8.))
                                    .flex()
                                    .justify_center()
                                    .child(gpui::deferred(s).with_priority(2))
                            })),
                    )
                    .children(info_bar)
                    .children(about),
            )
    }
}

impl WatchPage {
    fn render_overlay_chat(&self, settings: &crate::settings::Settings, bare: bool, cx: &mut Context<Self>) -> AnyElement {
        let [x, y, w, h] = settings.layout.overlay_rect;
        let rect = settings.layout.overlay_rect;
        let dock = ChatDock::global(cx);
        let app_state = self.app_state.clone();
        div()
            .id("overlay-chat")
            .absolute()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .left(gpui::relative(x))
            .top(gpui::relative(y))
            .w(gpui::relative(w))
            .h(gpui::relative(h))
            .flex()
            .flex_col()
            .border(px(theme::border_w()))
            .border_color(if bare { gpui::transparent_black() } else { theme::border() })
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                this.overlay_hovered = *hovered;
                if *hovered {
                    this.overlay_left_at = None;
                    this.overlay_hide = None;
                } else {
                    this.overlay_left_at = Some(std::time::Instant::now());
                    this.overlay_hide = Some(cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(OVERLAY_HIDE_DELAY).await;
                        this.update(cx, |_, cx| cx.notify()).ok();
                    }));
                }
                cx.notify();
            }))
            .when(!bare, |d| d.child(
                div()
                    .id("overlay-chat-handle")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .h(px(24.))
                    .px_2()
                    .bg(theme::marker())
                    .cursor(gpui::CursorStyle::OpenHand)
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.overlay_drag = Some(OverlayDrag { resize: false, start: e.position, rect });
                    }))
                    .child(widgets::label_text("Chat", 9.).text_color(theme::on_marker()))
                    .child(div().flex_1())
                    .child(div().text_size(px(9.)).font_family(theme::mono_font()).text_color(theme::on_marker()).child("BG"))
                    .child(
                        div()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                widgets::Slider::new("overlay-opacity", settings.layout.overlay_opacity, 0.05, 1.0, move |v, _, cx| {
                                    app_state.update(cx, |s, cx| s.update_settings(cx, |st| st.layout.overlay_opacity = v));
                                })
                                .width(px(72.)),
                            ),
                    ),
            ))
            .child(div().flex_1().min_h_0().child(AnyView::from(dock).cached(StyleRefinement::default().size_full())))
            .when(!bare, |d| d.child(
                div()
                    .id("overlay-chat-resize")
                    .absolute()
                    .bottom_0()
                    .right_0()
                    .size(px(14.))
                    .bg(theme::marker())
                    .border_l(px(theme::border_w()))
                    .border_t(px(theme::border_w()))
                    .border_color(theme::border())
                    .cursor(gpui::CursorStyle::ResizeUpLeftDownRight)
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.overlay_drag = Some(OverlayDrag { resize: true, start: e.position, rect });
                    })),
            ))
            .into_any_element()
    }

    fn pip_placeholder(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .bg(theme::well())
            .child(widgets::icon("pip").size(px(40.)).text_color(theme::text_muted()))
            .child(widgets::display_text("Playing in picture in picture", 14.).text_color(theme::text()))
            .child(widgets::button("pip-back", "Bring it back", widgets::ButtonStyle::Secondary, cx.listener(|this, _, _, cx| this.exit_pip(cx))))
            .into_any_element()
    }

    fn is_pip(&self, player: &Entity<PlayerView>) -> bool {
        self.pip.as_ref().is_some_and(|(_, p)| p == player)
    }

    fn render_grid(&self, strip: f32, cx: &mut Context<Self>) -> AnyElement {
        let n = self.slots.len();
        if n == 1 {
            if self.is_pip(&self.slots[0].player) {
                return self.pip_placeholder(cx);
            }
            return self.slots[0].player.clone().into_any_element();
        }
        let tiles = div().size_full().flex().flex_col().gap(px(2.)).bg(theme::border());
        if self.spotlight {
            return tiles
                .child(div().flex_1().min_h_0().flex().child(self.render_tile(self.active, TileKind::Front, strip, cx)))
                .child(
                    div()
                        .h(gpui::relative(0.22))
                        .flex_none()
                        .flex()
                        .justify_center()
                        .gap(px(2.))
                        .bg(theme::bg())
                        .children((0..n).filter(|&i| i != self.active).map(|i| {
                            let mut small = div().h_full().flex_initial().min_w_0().flex();
                            small.style().aspect_ratio = Some(16. / 9.);
                            small.child(self.render_tile(i, TileKind::Small, 0., cx))
                        })),
                )
                .into_any_element();
        }
        let cols = grid_columns(self.split, n);
        let rows: Vec<Vec<usize>> = (0..n).collect::<Vec<_>>().chunks(cols).map(|c| c.to_vec()).collect();
        tiles
            .children(rows.into_iter().map(|row| {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(2.))
                    .children(row.into_iter().map(|i| self.render_tile(i, TileKind::Grid, if i < cols { strip } else { 0. }, cx)))
            }))
            .into_any_element()
    }

    fn render_tile(&self, i: usize, kind: TileKind, top: f32, cx: &mut Context<Self>) -> AnyElement {
        let slot = &self.slots[i];
        let focused = i == self.active;
        let info = slot.player.read(cx).info().cloned();
        let name = info.as_ref().map(|i| i.channel_name.clone()).unwrap_or_default();
        let thumb = slot.stream.as_ref().map(|s| s.thumbnail.clone()).filter(|t| !t.is_empty()).or_else(|| info.as_ref().map(|i| i.thumbnail.clone())).unwrap_or_default();
        let muted = slot.player.read(cx).player().status().muted;
        let ink = if focused { theme::on_accent() } else { theme::text() };
        let dragged = cx.has_active_drag().then(|| self.dragged_tile.get()).flatten().filter(|&d| d < self.slots.len());
        let group = gpui::SharedString::from(format!("tile-{i}"));
        let to_front = self.spotlight && (i == self.active || dragged == Some(self.active));
        let dragged_cell = self.dragged_tile.clone();
        div()
            .id(("tile", slot.player.entity_id().as_u64() as usize))
            .group(group.clone())
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(gpui::black())
            .on_click(cx.listener(move |this, _, window, cx| this.focus_stream(i, window, cx)))
            .on_drag(DraggedTile { ix: i, name: name.to_uppercase(), thumb, offset: Default::default() }, move |d, offset, _, cx| {
                dragged_cell.set(Some(d.ix));
                cx.new(|_| DraggedTile { offset, ..d.clone() })
            })
            .on_drop(cx.listener(move |this, d: &DraggedTile, window, cx| this.drop_tile(d.ix, i, window, cx)))
            .child(if self.is_pip(&slot.player) { self.pip_placeholder(cx) } else { slot.player.clone().into_any_element() })
            .when(kind == TileKind::Grid && focused, |d| d.child(div().absolute().inset_0().border(px(3.)).border_color(theme::accent())))
            .child(
                div()
                    .absolute()
                    .top(px(8. + top))
                    .left_2()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .py_0p5()
                    .rounded(theme::radius_sm())
                    .bg(if focused { theme::accent() } else { theme::overlay() })
                    .border_1()
                    .border_color(theme::border())
                    .child(widgets::icon(if muted { "volume-x" } else { "volume" }).size_3p5().text_color(ink))
                    .max_w(gpui::relative(0.75))
                    .child(widgets::fit_name("tile-name", name.to_uppercase()).min_w_0().font_family(theme::mono_font()).text_size(px(11.)).text_color(ink)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(8. + top))
                    .right_2()
                    .flex()
                    .gap_1()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .map(|d| match kind {
                        TileKind::Grid => d.child(
                            widgets::icon_button(("tile-front", i), "spotlight", cx.listener(move |this, _, window, cx| this.set_spotlight(Some(i), window, cx)))
                                .bg(theme::overlay())
                                .tooltip(|_, cx| Tooltip::view("Bring to the front", cx)),
                        ),
                        TileKind::Front => d.child(
                            widgets::icon_button("tile-grid", "grid", cx.listener(|this, _, window, cx| this.set_spotlight(None, window, cx)))
                                .bg(theme::overlay())
                                .tooltip(|_, cx| Tooltip::view("Back to the grid", cx)),
                        ),
                        TileKind::Small => d,
                    })
                    .child(
                        widgets::icon_button(("close-tile", i), "x", cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.remove_stream(i, window, cx);
                        }))
                        .bg(theme::overlay())
                        .tooltip(|_, cx| Tooltip::view("Close stream", cx)),
                    ),
            )
            .when(dragged == Some(i), |d| {
                d.child(div().absolute().inset_0().bg(theme::bg().opacity(0.78)).border_2().border_color(theme::border()))
            })
            .when(dragged.is_some_and(|d| d != i), |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_1()
                        .border_color(theme::accent().opacity(0.45))
                        .group_drag_over::<DraggedTile>(group.clone(), |s| s.border(px(3.)).border_color(theme::accent()).bg(theme::accent().opacity(0.18)))
                        .child(
                            div()
                                .invisible()
                                .group_drag_over::<DraggedTile>(group, |s| s.visible())
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .px_3()
                                .py_1p5()
                                .rounded(theme::radius_sm())
                                .bg(theme::accent())
                                .shadow_md()
                                .text_sm()
                                .text_color(theme::on_accent())
                                .child(widgets::icon(if to_front { "spotlight" } else { "swap" }).size_4().text_color(theme::on_accent()))
                                .child(if to_front { "bring to the front" } else { "swap places" }),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_add_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<(AddTo, AnyElement)> {
        let (input, _, to) = self.adding.as_ref()?;
        let (input, to) = (input.clone(), *to);
        let typed = input.read(cx).text().to_string();
        let searching = !typed.trim().is_empty();
        let state = self.app_state.read(cx);
        let watching: Vec<String> = self.slots.iter().filter_map(|s| s.player.read(cx).info().map(|i| i.channel_login.to_lowercase())).collect();
        let mut picks: Vec<(String, String, String, u64)> = if searching {
            Vec::new()
        } else if state.live.is_empty() {
            state.popular.iter().map(|s| (s.login.clone(), s.display_name.clone(), s.avatar.clone(), s.viewers)).collect()
        } else {
            state
                .live
                .iter()
                .map(|s| {
                    let avatar = state.users.get(&s.user_id).map(|u| u.profile_image_url.clone()).unwrap_or_default();
                    (s.user_login.clone(), s.user_name.clone(), avatar, s.viewer_count)
                })
                .collect()
        };
        picks.retain(|p| !watching.contains(&p.0.to_lowercase()));
        picks.sort_by_key(|p| std::cmp::Reverse(p.3));
        picks.truncate(8);
        let floating = self.fullscreen || self.theater;
        let below = to == AddTo::NewTab || floating;
        let corner = if below { gpui::Anchor::TopRight } else { gpui::Anchor::BottomRight };
        let results = if searching { self.add_search.results().to_vec() } else { Vec::new() };
        let selected = self.add_search.selected();
        let loading = self.add_search.loading();
        let title = match to {
            AddTo::Grid => "Add a stream",
            AddTo::NewTab => "Open in a new tab",
        };
        let hint = if searching {
            "Pick a result, or press Enter to open the channel you typed."
        } else {
            match to {
                AddTo::Grid => "Pick a live channel below, or type to search Twitch. Click a stream to hear it.",
                AddTo::NewTab => "Pick a live channel below, or type to search Twitch.",
            }
        };
        let pick = cx.listener(move |this, i: &usize, window, cx| {
            if let Some(login) = this.add_search.login_at(*i) {
                this.adding = None;
                this.add_search.clear();
                this.add_to(to, &login, window, cx);
            }
        });
        Some((
            to,
            popover_layer(
                gpui::anchored().anchor(corner).snap_to_window_with_margin(px(8.)).child(
                    div()
                        .id("add-stream-popover")
                        .occlude()
                        .when(below, |d| d.mt_2())
                        .when(!below, |d| d.mb_2())
                        .w(px(300.))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_3()
                        .rounded(theme::radius_sm())
                        .bg(theme::surface_2())
                        .border(px(theme::border_w()))
                        .border_color(theme::border())
                        .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                            crate::clicks::dismissed(add_key(to));
                            this.adding = None;
                            this.add_search.clear();
                            cx.notify();
                        }))
                        .child(widgets::section_title(title))
                        .child(text_field(&input, window, cx).h(px(32.)).px_3())
                        .child(div().text_xs().text_color(theme::text_dim()).child(hint))
                        .when(searching && results.is_empty(), |d| {
                            d.child(div().text_xs().text_color(theme::text_dim()).child(if loading {
                                "Searching Twitch…"
                            } else {
                                "No channels found. Press Enter to use what you typed."
                            }))
                        })
                        .children(channel_search::result_rows(&results, selected, "add-search-result", pick))
                        .children(picks.into_iter().enumerate().map(|(i, (login, name, avatar, viewers))| {
                            div()
                                .id(("add-pick", i))
                                .flex()
                                .items_center()
                                .gap_2()
                                .p_1()
                                .rounded(theme::radius_sm())
                                .cursor_pointer()
                                .hover(|s| s.bg(theme::hover()))
                                .child(widgets::avatar(avatar, px(24.)))
                                .child(widgets::fit_name("pick-name", name).flex_1().min_w_0().text_sm().text_color(theme::text()))
                                .child(div().font_family(theme::mono_font()).text_size(px(11.)).text_color(theme::readable_on(theme::live(), theme::surface_2(), 4.5)).child(widgets::format_count(viewers)))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.adding = None;
                                    this.add_search.clear();
                                    this.add_to(to, &login, window, cx);
                                }))
                        })),
                ),
                floating,
            ),
        ))
    }
}

fn add_key(to: AddTo) -> &'static str {
    match to {
        AddTo::Grid => "watch-add",
        AddTo::NewTab => "watch-new-tab",
    }
}

/// Number of tiles per row. Side by side prefers more columns, stacked prefers more rows,
/// so the two layouts are transposes of each other and only diverge when it helps.
fn grid_columns(split: MultistreamLayout, n: usize) -> usize {
    if n < 2 {
        return 1;
    }
    let preferred = if n <= 4 { 2 } else { 3 };
    match split {
        MultistreamLayout::SideBySide => preferred.min(n),
        MultistreamLayout::Stacked => n.div_ceil(preferred.min(n)),
    }
}

fn p_muted_default(cx: &gpui::App) -> bool {
    AppState::global(cx).read(cx).settings.player.muted
}

pub(super) fn popover_layer(popover: gpui::Anchored, in_floating_strip: bool) -> AnyElement {
    if in_floating_strip {
        popover.into_any_element()
    } else {
        gpui::deferred(popover).with_priority(3).into_any_element()
    }
}

#[cfg(test)]
mod layout_tests {
    use super::grid_columns;
    use crate::settings::MultistreamLayout;

    #[test]
    fn stacked_is_the_transpose_of_side_by_side() {
        // Two streams: side by side, or one above the other.
        assert_eq!(grid_columns(MultistreamLayout::SideBySide, 2), 2);
        assert_eq!(grid_columns(MultistreamLayout::Stacked, 2), 1);
        // Three and four streams land on the same 2x2 grid either way.
        for n in [3, 4] {
            assert_eq!(grid_columns(MultistreamLayout::SideBySide, n), 2);
            assert_eq!(grid_columns(MultistreamLayout::Stacked, n), 2);
        }
        // Five and six streams swap between three columns and two (three stacked rows).
        for n in [5, 6] {
            assert_eq!(grid_columns(MultistreamLayout::SideBySide, n), 3);
            assert_eq!(grid_columns(MultistreamLayout::Stacked, n), 2);
        }
    }
}
