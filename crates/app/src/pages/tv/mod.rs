mod bars;
mod screen;
mod tuner;

use std::time::{Duration, Instant};

use gpui::{
    App, AppContext, AsyncWindowContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyBinding, MouseMoveEvent, ParentElement, Render, Styled,
    Subscription, Task, WeakEntity, Window, WindowHandle, actions, div,
};
use twitch::gql::StreamCard;

use crate::chat::dock::ChatDock;
use crate::nav::{self, NavRequest};
use crate::pages::pip::{self, PipOwner, PipView};
use crate::player_view::{FullscreenSync, PlayerEvent, PlayerView};
use crate::theme;
use crate::widgets::input::TextInput;

actions!(tv, [NextChannel, PrevChannel, ToggleAutoFlip]);

pub fn bind_keys(cx: &mut App) {
    let ctx = Some("Tv && !TextInput");
    cx.bind_keys([
        KeyBinding::new("n", NextChannel, ctx),
        KeyBinding::new("pageup", NextChannel, ctx),
        KeyBinding::new("b", PrevChannel, ctx),
        KeyBinding::new("pagedown", PrevChannel, ctx),
        KeyBinding::new("a", ToggleAutoFlip, ctx),
    ]);
}

const STATIC_MS: u64 = 850;
const SETTLE_MS: u64 = 600;
const MIN_LOAD_GAP: Duration = Duration::from_millis(1500);
const REFILL_COOLDOWN: Duration = Duration::from_secs(5);

pub enum TvEvent {
    LayoutChanged,
    ReturnedFromPip,
}

#[derive(Clone, Copy, PartialEq)]
pub enum TvMode {
    Top,
    Anything,
    Category,
    NoPixel,
}

pub struct TvPage {
    player: Entity<PlayerView>,
    mode: TvMode,
    interval: u64,
    auto_paused: bool,
    pool: Vec<StreamCard>,
    category: Option<String>,
    chosen_category: Option<String>,
    cat_open: bool,
    cat_input: Option<(Entity<TextInput>, Subscription)>,
    cat_results: Vec<(String, Option<u64>)>,
    cat_searching: bool,
    cat_search_failed: bool,
    cat_needs_sign_in: bool,
    cat_search: Option<Task<()>>,
    history: Vec<(StreamCard, u32)>,
    history_pos: usize,
    channel_no: u32,
    switched_at: Instant,
    loading: bool,
    active: bool,
    error: Option<String>,
    next_flip: Option<Task<()>>,
    pending_load: Option<Task<()>>,
    last_load: Option<Instant>,
    last_refill: Option<Instant>,
    flip_at: Option<Instant>,
    focus: FocusHandle,
    on_page: bool,
    pub fullscreen: bool,
    pub theater: bool,
    fullscreen_sync: FullscreenSync,
    fullscreen_wake: Option<Task<()>>,
    pip: Option<WindowHandle<PipView>>,
    buttons_hidden: bool,
    hide_buttons: Option<Task<()>>,
    _player_sub: Option<Subscription>,
}

impl EventEmitter<TvEvent> for TvPage {}

impl Focusable for TvPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TvPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let player = cx.new(|cx| {
            let mut p = PlayerView::new(cx);
            p.console = false;
            p.compact = true;
            p
        });
        Self {
            player,
            mode: TvMode::Top,
            interval: 45,
            auto_paused: false,
            pool: Vec::new(),
            category: None,
            chosen_category: None,
            cat_open: false,
            cat_input: None,
            cat_results: Vec::new(),
            cat_searching: false,
            cat_search_failed: false,
            cat_needs_sign_in: false,
            cat_search: None,
            history: Vec::new(),
            history_pos: 0,
            channel_no: 0,
            switched_at: Instant::now() - Duration::from_secs(60),
            loading: false,
            active: false,
            error: None,
            next_flip: None,
            pending_load: None,
            last_load: None,
            last_refill: None,
            flip_at: None,
            focus: cx.focus_handle(),
            on_page: false,
            fullscreen: false,
            theater: false,
            fullscreen_sync: FullscreenSync::default(),
            fullscreen_wake: None,
            pip: None,
            buttons_hidden: false,
            hide_buttons: None,
            _player_sub: None,
        }
    }

    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.on_page = true;
        if self._player_sub.is_none() {
            self._player_sub = Some(cx.subscribe_in(&self.player, window, |this, _, ev: &PlayerEvent, window, cx| {
                this.on_player_event(ev, window, cx)
            }));
        }
        let fh = self.player.focus_handle(cx);
        window.focus(&fh, cx);
        if self.pip.is_some() {
            self.exit_pip(cx);
            return;
        }
        if self.active {
            return;
        }
        self.active = true;
        if self.history.is_empty() {
            self.flip(window, cx);
        } else if let Some((s, _)) = self.history.get(self.history_pos).cloned() {
            self.tune(s, window, cx);
        }
    }

    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.on_page = false;
        if self.theater {
            self.theater = false;
            cx.emit(TvEvent::LayoutChanged);
        }
        if self.pip.is_none() {
            self.stop(cx);
        }
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.active = false;
        self.next_flip = None;
        self.pending_load = None;
        self.flip_at = None;
        if let Some(handle) = self.pip.take() {
            cx.defer(move |cx| {
                handle.update(cx, |_, window, _| window.remove_window()).ok();
            });
        }
        self.player.update(cx, |p, cx| {
            p.in_pip = false;
            p.stop(cx);
        });
        ChatDock::global(cx).update(cx, |d, cx| d.player_stopped(cx));
        cx.notify();
    }

    pub fn in_pip(&self) -> bool {
        self.pip.is_some()
    }

    pub fn focus_player(&self, window: &mut Window, cx: &mut gpui::App) {
        let focus = self.player.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    pub fn pip_player_focus(&self, cx: &gpui::App) -> Option<FocusHandle> {
        self.pip.is_some().then(|| self.player.read(cx).focus_handle(cx))
    }

    fn on_player_event(&mut self, ev: &PlayerEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            PlayerEvent::ToggleFullscreen if self.pip.is_some() => self.exit_pip(cx),
            PlayerEvent::ToggleFullscreen => self.set_fullscreen(!self.fullscreen, window, cx),
            PlayerEvent::ExitFullscreen if self.pip.is_some() => self.exit_pip(cx),
            PlayerEvent::ExitFullscreen => {
                self.escape(window, cx);
            }
            PlayerEvent::ToggleTheater => self.toggle_theater(window, cx),
            PlayerEvent::TogglePip => self.toggle_pip(window, cx),
            PlayerEvent::ToggleOverlayChat => {}
        }
    }

    fn set_fullscreen(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.fullscreen == on {
            return;
        }
        self.fullscreen = on;
        if self.fullscreen_sync.requested(on, window.is_fullscreen(), Instant::now()) {
            window.toggle_fullscreen();
        }
        cx.emit(TvEvent::LayoutChanged);
        cx.notify();
        self.wake_fullscreen(window, cx);
    }

    fn sync_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let step = self.fullscreen_sync.sync(self.fullscreen, window.is_fullscreen(), Instant::now());
        if step.toggle {
            window.toggle_fullscreen();
        }
        if let Some(on) = step.adopted {
            self.fullscreen = on;
            cx.emit(TvEvent::LayoutChanged);
            cx.notify();
        }
    }

    fn wake_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.fullscreen_sync.is_pending() {
            return;
        }
        self.fullscreen_wake = Some(cx.spawn_in(window, async move |this: WeakEntity<TvPage>, cx| loop {
            cx.background_executor().timer(Duration::from_millis(25)).await;
            let pending = this
                .update_in(cx, |this, window, cx| {
                    this.sync_fullscreen(window, cx);
                    this.fullscreen_sync.is_pending()
                })
                .unwrap_or(false);
            if !pending {
                break;
            }
        }));
    }

    pub fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.cat_open {
            self.close_category_picker(window, cx);
            return true;
        }
        if self.fullscreen {
            self.set_fullscreen(false, window, cx);
            true
        } else if self.theater {
            self.toggle_theater(window, cx);
            true
        } else {
            false
        }
    }

    fn toggle_theater(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.theater = !self.theater;
        if !self.theater && self.buttons_hidden {
            crate::mac::set_window_buttons_hidden(window, false);
            self.buttons_hidden = false;
        }
        cx.emit(TvEvent::LayoutChanged);
        cx.notify();
    }

    pub fn poke_window_buttons(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.buttons_hidden {
            crate::mac::set_window_buttons_hidden(window, false);
            self.buttons_hidden = false;
        }
        self.hide_buttons = Some(cx.spawn_in(window, async move |this: WeakEntity<TvPage>, cx: &mut AsyncWindowContext| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            this.update_in(cx, |this, window, _| {
                if this.theater && !this.fullscreen {
                    crate::mac::set_window_buttons_hidden(window, true);
                    this.buttons_hidden = true;
                }
            })
            .ok();
        }));
    }

    fn toggle_pip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pip.is_some() {
            self.exit_pip(cx);
            return;
        }
        if self.player.read(cx).info().is_none() {
            return;
        }
        if self.fullscreen {
            self.set_fullscreen(false, window, cx);
        }
        if self.theater {
            self.toggle_theater(window, cx);
        }
        self.player.update(cx, |p, _| p.in_pip = true);
        let opening = pip::open(self.player.clone(), PipOwner::Tv(cx.entity().downgrade()), window, cx);
        cx.spawn(async move |this, cx| {
            let result = opening.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(handle) = result {
                    this.pip = Some(handle);
                } else {
                    this.player.update(cx, |p, _| p.in_pip = false);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn exit_pip(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.pip.take() {
            cx.defer(move |cx| {
                handle.update(cx, |_, window, _| window.remove_window()).ok();
            });
            self.player.update(cx, |p, cx| {
                p.in_pip = false;
                cx.notify();
            });
            if !self.on_page {
                nav::navigate(cx, NavRequest::Tv);
            }
            cx.emit(TvEvent::ReturnedFromPip);
            cx.notify();
        }
    }

    pub fn pip_closed(&mut self, cx: &mut Context<Self>) {
        if self.pip.take().is_some() {
            self.player.update(cx, |p, _| p.in_pip = false);
            if !self.on_page {
                self.stop(cx);
            }
            cx.emit(TvEvent::ReturnedFromPip);
            cx.notify();
        }
    }

    fn current(&self) -> Option<&StreamCard> {
        self.history.get(self.history_pos).map(|(s, _)| s)
    }
}

impl Render for TvPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_fullscreen(window, cx);
        let since = self.switched_at.elapsed();
        let static_on = since < Duration::from_millis(STATIC_MS);
        let osd = since < Duration::from_secs(4);
        let chrome = !self.fullscreen && !self.theater;
        let lower_third = !chrome && since < Duration::from_secs(7);
        if osd || lower_third {
            window.request_animation_frame();
        }
        let current = self.current().cloned();

        let screen = self.render_screen(since, static_on, osd, lower_third, &current, cx);
        let chrome_bars = chrome.then(|| self.render_bars(current, window, cx));

        div()
            .id("tv-page")
            .key_context("Tv")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NextChannel, window, cx| this.flip(window, cx)))
            .on_action(cx.listener(|this, _: &PrevChannel, window, cx| this.prev(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleAutoFlip, window, cx| this.toggle_auto(window, cx)))
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, window, cx| {
                if this.theater {
                    this.poke_window_buttons(window, cx);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::bg())
            .child(screen)
            .children(chrome_bars.into_iter().flatten())
    }
}
