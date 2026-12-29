mod grid;
mod info;
mod panel;
mod streams;
pub mod tabs;

use gpui::{
    AppContext, Context, Entity, EventEmitter, Focusable, InteractiveElement,
    IntoElement, MouseButton, MouseMoveEvent, ParentElement, Render, Styled, Subscription, Window,
    div, px,
};
use twitch::gql::{Profile, SocialLink, StreamCard};

use crate::chat::dock::ChatDock;
use crate::player_view::{PlayerEvent, PlayerView, WatchInfo};
use crate::settings::MultistreamLayout;
use crate::state::AppState;
use crate::theme;
use crate::widgets::channel_search::ChannelSearch;
use crate::widgets::input::TextInput;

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
    strip_scroll: gpui::ScrollHandle,
    strip_shown: std::cell::Cell<Option<(usize, usize)>>,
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
            strip_scroll: Default::default(),
            strip_shown: Default::default(),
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

    fn primary(&self) -> &Entity<PlayerView> {
        &self.slots[0].player
    }

    fn is_pip(&self, player: &Entity<PlayerView>) -> bool {
        self.pip.as_ref().is_some_and(|(_, p)| p == player)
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
        if theme::set_chat_chrome_hidden(bare) | theme::set_chat_overlay(overlay) | backdrop {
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
        let tab_strip = strip_up.then(|| self.render_tab_strip(tab_popover, strip_grid_popover, floating, window, cx));
        let (strip_above, strip_over) = if floating { (None, tab_strip) } else { (tab_strip, None) };
        let strip_top = if self.fullscreen { 8. } else { 4. };
        let (room_left, room_right) = if self.fullscreen { (0., 0.) } else { crate::topbar::buttons_room(window) };
        let combined = settings.chat.combine_multistream_chat;
        let vp = window.viewport_size();
        let vertical = settings.layout.is_vertical(f32::from(vp.width), f32::from(vp.height));

        let info_bar = self.render_info_bar(combined, vertical, info_grid_popover, cx);
        let about = info_bar.is_some().then(|| self.render_about()).flatten();

        div()
            .id("watch-page")
            .size_full()
            .flex()
            .bg(theme::bg())
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, cx| {
                if this.theater {
                    this.poke_window_buttons(window, cx);
                }
                this.handle_overlay_drag(e, cx);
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
                                let console = self.slots.len() == 1 && !floating;
                                gpui::canvas(
                                    move |b, _, _| {
                                        cell.set(b);
                                        crate::frog::set_video(b, console);
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0()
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
                                    .child(gpui::deferred(s).with_priority(theme::z::TOOLTIP))
                            })),
                    )
                    .children(info_bar)
                    .children(about),
            )
    }
}
