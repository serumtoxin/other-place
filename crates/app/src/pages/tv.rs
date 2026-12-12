use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext, AsyncWindowContext, Bounds, Context, Entity, EventEmitter,
    FocusHandle, Focusable, InteractiveElement, IntoElement, KeyBinding, MouseMoveEvent,
    ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Task, WeakEntity, Window, WindowHandle, actions, anchored, canvas, deferred, div, point, prelude::*, px, size,
};
use twitch::gql::StreamCard;

use crate::chat::dock::ChatDock;
use crate::nav::{self, NavRequest};
use super::pip::{PipOwner, PipView};
use crate::player_view::{PlayerEvent, PlayerView, WatchInfo};
use crate::runtime;
use crate::theme;
use crate::state::AppState;
use crate::widgets::{self, Select, Tooltip, icon};
use crate::widgets::input::{InputEvent, TextInput, text_field};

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
    cat_results: Vec<(String, u64)>,
    cat_searching: bool,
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
    fullscreen_changed_at: Option<Instant>,
    pip: Option<WindowHandle<PipView>>,
    buttons_hidden: bool,
    hide_buttons: Option<Task<()>>,
    _player_sub: Option<Subscription>,
}

impl EventEmitter<TvEvent> for TvPage {}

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
            fullscreen_changed_at: None,
            pip: None,
            buttons_hidden: false,
            hide_buttons: None,
            _player_sub: None,
        }
    }

    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.on_page = true;
        if self._player_sub.is_none() {
            self._player_sub = Some(cx.subscribe_in(&self.player, window, |this, _, ev: &PlayerEvent, window, cx| this.on_player_event(ev, window, cx)));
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

    fn on_player_event(&mut self, ev: &PlayerEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            PlayerEvent::ToggleFullscreen if self.pip.is_some() => self.exit_pip(cx),
            PlayerEvent::ToggleFullscreen => self.set_fullscreen(!self.fullscreen, window, cx),
            PlayerEvent::ExitFullscreen => {
                if self.fullscreen {
                    self.set_fullscreen(false, window, cx)
                } else if self.theater {
                    self.toggle_theater(window, cx)
                }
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
        if self.fullscreen_changed_at.is_some_and(|t| t.elapsed() < Duration::from_millis(900)) {
            return;
        }
        self.fullscreen_changed_at = Some(Instant::now());
        self.fullscreen = on;
        if window.is_fullscreen() != on {
            window.toggle_fullscreen();
        }
        cx.emit(TvEvent::LayoutChanged);
        cx.notify();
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
        let opening = super::pip::open(self.player.clone(), PipOwner::Tv(cx.entity().downgrade()), window, cx);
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
            cx.notify();
        }
    }

    pub fn pip_closed(&mut self, cx: &mut Context<Self>) {
        if self.pip.take().is_some() {
            self.player.update(cx, |p, _| p.in_pip = false);
            if !self.on_page {
                self.stop(cx);
            }
            cx.notify();
        }
    }

    fn toggle_auto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.auto_paused = !self.auto_paused;
        self.schedule_flip(window, cx);
        cx.notify();
    }

    fn set_mode(&mut self, mode: TvMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            self.pool.clear();
            self.category = None;
            self.flip(window, cx);
        }
    }

    fn pick_category(&mut self, name: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = TvMode::Category;
        self.chosen_category = name;
        self.pool.clear();
        self.category = None;
        self.history.truncate(self.history_pos + 1);
        self.flip(window, cx);
        cx.notify();
    }

    fn open_category_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cat_input.is_none() {
            let input = cx.new(|cx| TextInput::new("search categories…", cx));
            let sub = cx.subscribe_in(&input, window, |this: &mut TvPage, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Changed => {
                    let q = input.read(cx).text().to_string();
                    this.search_categories(q, cx);
                }
                InputEvent::Submit => {
                    let empty = input.read(cx).text().trim().is_empty();
                    let pick = if empty { Some(None) } else { this.cat_results.first().map(|(n, _)| Some(n.clone())) };
                    if let Some(pick) = pick {
                        this.close_category_picker(window, cx);
                        this.pick_category(pick, window, cx);
                    }
                }
                InputEvent::Escape => this.close_category_picker(window, cx),
                _ => {}
            });
            self.cat_input = Some((input, sub));
        }
        if let Some((input, _)) = &self.cat_input {
            input.update(cx, |i, cx| i.set_text("", cx));
            let fh = input.focus_handle(cx);
            window.focus(&fh, cx);
        }
        self.cat_results.clear();
        self.cat_searching = false;
        self.cat_open = true;
        cx.notify();
    }

    fn close_category_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cat_open = false;
        self.cat_search = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn search_categories(&mut self, text: String, cx: &mut Context<Self>) {
        let q = text.trim().to_lowercase();
        if q.is_empty() {
            self.cat_results.clear();
            self.cat_searching = false;
            self.cat_search = None;
            cx.notify();
            return;
        }
        let known: Vec<(String, u64)> = AppState::global(cx)
            .read(cx)
            .top_games
            .iter()
            .filter(|g| g.name.to_lowercase().contains(&q))
            .map(|g| (g.name.clone(), g.viewers))
            .collect();
        self.cat_results = known.clone();
        self.cat_searching = true;
        cx.notify();
        self.cat_search = Some(cx.spawn(async move |this: WeakEntity<TvPage>, cx: &mut gpui::AsyncApp| {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let found = runtime::spawn(async move { twitch::gql::search_categories(&runtime::http(), &q).await }).await;
            this.update(cx, |this, cx| {
                let mut results = known;
                for g in found.unwrap_or_default() {
                    if !results.iter().any(|(n, _)| n.eq_ignore_ascii_case(&g.name)) {
                        results.push((g.name, g.viewers));
                    }
                }
                results.sort_by_key(|(_, v)| std::cmp::Reverse(*v));
                this.cat_results = results;
                this.cat_searching = false;
                cx.notify();
            })
            .ok();
        }));
    }

    fn flip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history_pos + 1 < self.history.len() {
            self.history_pos += 1;
            let (s, no) = self.history[self.history_pos].clone();
            self.channel_no = no;
            self.tune(s, window, cx);
            return;
        }
        if self.pool.is_empty() {
            self.refill(window, cx);
            return;
        }
        let recent: Vec<String> = self.history.iter().rev().take(20).map(|(s, _)| s.login.clone()).collect();
        let candidates: Vec<usize> = (0..self.pool.len()).filter(|i| !recent.contains(&self.pool[*i].login)).collect();
        let ix = if candidates.is_empty() { rand::random_range(0..self.pool.len()) } else { candidates[rand::random_range(0..candidates.len())] };
        let stream = self.pool.swap_remove(ix);
        let no = loop {
            let n = rand::random_range(2..100);
            if n != self.channel_no {
                break n;
            }
        };
        self.channel_no = no;
        self.history.push((stream.clone(), no));
        if self.history.len() > 50 {
            self.history.remove(0);
        }
        self.history_pos = self.history.len() - 1;
        self.tune(stream, window, cx);
    }

    fn prev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history_pos > 0 {
            self.history_pos -= 1;
            let (s, no) = self.history[self.history_pos].clone();
            self.channel_no = no;
            self.tune(s, window, cx);
        }
    }

    fn refill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        if let Some(left) = self.last_refill.map(|t| REFILL_COOLDOWN.saturating_sub(t.elapsed())).filter(|d| !d.is_zero()) {
            self.loading = true;
            cx.spawn_in(window, async move |this: WeakEntity<TvPage>, cx: &mut AsyncWindowContext| {
                cx.background_executor().timer(left).await;
                this.update_in(cx, |this, window, cx| {
                    this.loading = false;
                    if this.active && this.pool.is_empty() {
                        this.refill(window, cx);
                    }
                })
                .ok();
            })
            .detach();
            cx.notify();
            return;
        }
        self.last_refill = Some(Instant::now());
        self.loading = true;
        self.error = None;
        let mode = self.mode;
        let chosen = self.chosen_category.clone();
        cx.spawn_in(window, async move |this: WeakEntity<TvPage>, cx: &mut AsyncWindowContext| {
            let pick: u64 = rand::random();
            let result = runtime::spawn(async move {
                let http = runtime::http();
                match mode {
                    TvMode::Top => twitch::gql::top_100(&http).await.map(|l| (None, l)),
                    TvMode::Anything => twitch::gql::random_streams(&http).await.map(|l| (None, l)),
                    TvMode::Category => match chosen {
                        Some(name) => {
                            let sort = ["VIEWER_COUNT_ASC", "VIEWER_COUNT", "RECENT"][(pick % 3) as usize];
                            twitch::gql::game_streams(&http, &name, 100, Some(sort)).await.map(|(g, l)| (Some(g.name), l))
                        }
                        None => twitch::gql::random_category_streams(&http, pick).await.map(|(g, l)| (Some(g.name), l)),
                    },
                    TvMode::NoPixel => match twitch::gql::event_streams(&http, "nopixel-v").await {
                        Ok(l) if !l.is_empty() => Ok((None, l)),
                        other => {
                            if let Err(e) = other {
                                log::warn!("nopixel event list: {e:#}");
                            }
                            twitch::gql::tagged_streams(&http, "Grand Theft Auto V", "NoPixel", 100).await.map(|l| (None, l))
                        }
                    },
                }
            })
            .await;
            this.update_in(cx, |this, window, cx| {
                this.loading = false;
                match result {
                    Ok((category, list)) if !list.is_empty() => {
                        this.pool = list;
                        this.category = category;
                        this.flip(window, cx);
                    }
                    Ok(_) => this.error = Some("No streams found, try again".into()),
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn tune(&mut self, stream: StreamCard, window: &mut Window, cx: &mut Context<Self>) {
        if !self.active {
            return;
        }
        let st = self.player.read(cx).player().status();
        crate::sound::play_static_at(st.volume, st.muted, self.channel_no);
        self.switched_at = Instant::now();
        let info = WatchInfo {
            channel_name: stream.display_name.clone(),
            title: stream.title.clone(),
            game: stream.game.clone(),
            thumbnail: stream.thumbnail.clone(),
            ..WatchInfo::live(&stream.login)
        };
        let mut wait = Duration::from_millis(SETTLE_MS);
        if let Some(t) = self.last_load {
            wait = wait.max(MIN_LOAD_GAP.saturating_sub(t.elapsed()));
        }
        self.pending_load = Some(cx.spawn_in(window, async move |this: WeakEntity<TvPage>, cx: &mut AsyncWindowContext| {
            cx.background_executor().timer(wait).await;
            this.update_in(cx, |this, window, cx| {
                if !this.active {
                    return;
                }
                this.last_load = Some(Instant::now());
                this.player.update(cx, |p, cx| p.open(info.clone(), cx));
                let player = this.player.read(cx).player();
                ChatDock::global(cx).update(cx, |d, cx| d.set_watching(Some(&info), Some(player), window, cx));
            })
            .ok();
        }));
        self.schedule_flip(window, cx);
        cx.spawn_in(window, async move |this: WeakEntity<TvPage>, cx: &mut AsyncWindowContext| {
            for _ in 0..(STATIC_MS / 33 + 2) {
                cx.background_executor().timer(Duration::from_millis(33)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn schedule_flip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.next_flip = None;
        self.flip_at = None;
        if self.interval == 0 || self.auto_paused || !self.active {
            return;
        }
        let at = Instant::now() + Duration::from_secs(self.interval);
        self.flip_at = Some(at);
        self.next_flip = Some(cx.spawn_in(window, async move |this: WeakEntity<TvPage>, cx: &mut AsyncWindowContext| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let done = Instant::now() >= at;
            let ok = this
                .update_in(cx, |this, window, cx| {
                    if done {
                        this.flip(window, cx);
                    } else {
                        cx.notify();
                    }
                })
                .is_ok();
            if done || !ok {
                break;
            }
        }));
    }

    fn current(&self) -> Option<&StreamCard> {
        self.history.get(self.history_pos).map(|(s, _)| s)
    }
}

impl Focusable for TvPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn noise(seed: &mut u32) -> f32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    *seed as f32 / u32::MAX as f32
}

fn channel_tag(no: u32, big: bool) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(if big { 10. } else { 6. }))
        .px(px(if big { 14. } else { 8. }))
        .py(px(if big { 4. } else { 1. }))
        .bg(theme::bg())
        .border_1()
        .border_color(theme::border())
        .child(div().size(px(if big { 7. } else { 5. })).rounded_full().bg(theme::accent()))
        .child(div().font_family(theme::mono_font()).text_size(px(if big { 12. } else { 10. })).text_color(theme::text_dim()).child("ch"))
        .child(widgets::display_text(if no > 0 { format!("{no:02}") } else { "--".into() }, if big { 36. } else { 18. }).text_color(theme::text()))
}

fn screen_message(title: impl Into<SharedString>, detail: Option<String>) -> gpui::Div {
    let title: SharedString = title.into();
    let mono = |sz: f32| div().font_family(theme::mono_font()).text_size(px(sz));
    div().absolute().inset_0().flex().items_center().justify_center().child(
        div()
            .flex()
            .max_w(px(440.))
            .bg(theme::bg())
            .border_1()
            .border_color(theme::border())
            .child(div().w(px(2.)).flex_none().bg(theme::accent()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_4()
                    .py_3()
                    .child(mono(10.).text_color(theme::text_dim()).child("other.place — tuner"))
                    .child(
                        mono(14.)
                            .flex()
                            .gap_2()
                            .text_color(theme::text())
                            .child(div().text_color(theme::accent_ink()).child("›"))
                            .child(SharedString::from(title.to_lowercase())),
                    )
                    .when_some(detail, |d, t| d.child(mono(11.).text_color(theme::text_muted()).child(t))),
            ),
    )
}

impl Render for TvPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settling = self.fullscreen_changed_at.is_some_and(|t| t.elapsed() < Duration::from_millis(1500));
        if self.fullscreen && !window.is_fullscreen() && !settling {
            self.fullscreen = false;
            cx.emit(TvEvent::LayoutChanged);
        }
        let since = self.switched_at.elapsed();
        let static_on = since < Duration::from_millis(STATIC_MS);
        let osd = since < Duration::from_secs(4);
        let chrome = !self.fullscreen && !self.theater;
        let lower_third = !chrome && since < Duration::from_secs(7);
        if osd || lower_third {
            window.request_animation_frame();
        }
        let current = self.current().cloned();
        let frame_seed = (since.as_millis() / 33) as u32 + 1;

        let t = (since.as_secs_f32() * 1000. / STATIC_MS as f32).clamp(0., 1.);
        let lift = ((t - 0.5) / 0.5).clamp(0., 1.);
        let (paper, ink, moss) = (theme::bg(), theme::text(), theme::accent());
        let noise_canvas = canvas(
            |bounds, _, _| bounds,
            move |bounds: Bounds<Pixels>, _, window, _| {
                let step = 18.;
                let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let cols = (w / step) as usize + 1;
                let rows = (h / step) as usize + 1;
                let grow = (t / 0.14).clamp(0., 1.);
                let band = (t * 2.2).fract() * (h + 160.) - 80.;
                let mut seed = frame_seed.wrapping_mul(2_654_435_761).max(1);
                for y in 0..rows {
                    for x in 0..cols {
                        let v = noise(&mut seed);
                        let jitter = noise(&mut seed);
                        let diag = (x as f32 / cols as f32 + y as f32 / rows as f32) / 2.;
                        let k = ((lift * 1.6 - diag * 0.6 - jitter * 0.15) / 0.35).clamp(0., 1.);
                        let stay = (1. - k) * grow;
                        if stay <= 0.01 {
                            continue;
                        }
                        let (cx_, cy_) = (x as f32 * step, y as f32 * step);
                        let origin = point(bounds.left() + px(cx_), bounds.top() + px(cy_));
                        let side = (step + 0.5) * (1. - k);
                        let inset = (step + 0.5 - side) / 2.;
                        window.paint_quad(gpui::fill(
                            Bounds::new(point(origin.x + px(inset), origin.y + px(inset)), size(px(side), px(side))),
                            paper.opacity(grow),
                        ));
                        let near = (1. - ((cy_ - band).abs() / 70.)).clamp(0., 1.);
                        let r = step * 0.5 * (v.powf(1.6) * 0.8 + near * 0.35).min(0.92) * stay;
                        if r < 0.6 {
                            continue;
                        }
                        let color = if v > 0.965 { moss } else { ink.opacity(0.85) };
                        let c = point(origin.x + px(step / 2. - r), origin.y + px(step / 2. - r));
                        window.paint_quad(gpui::fill(Bounds::new(c, size(px(r * 2.), px(r * 2.))), color).corner_radii(px(r)));
                    }
                }
            },
        )
        .absolute()
        .inset_0();
        let rings = div().absolute().inset_0().flex().items_center().justify_center().children((0..4).map(|i| {
            let k = ((t - i as f32 * 0.09) / 0.8).clamp(0., 1.);
            let d = 120. + k * 900.;
            div()
                .absolute()
                .size(px(d))
                .rounded_full()
                .border_1()
                .border_color(if i == 0 { moss } else { ink })
                .opacity((1. - k) * 0.5 * (1. - lift))
        }));
        let readout = {
            let mono = |sz: f32| div().font_family(theme::mono_font()).text_size(px(sz));
            let who = current.as_ref().map(|s| s.login.clone()).unwrap_or_default();
            let cursor = (since.as_millis() / 120) % 2 == 0;
            div().absolute().inset_0().flex().items_center().justify_center().opacity((1. - lift * 1.8).clamp(0., 1.)).child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_5()
                    .py_4()
                    .bg(paper)
                    .border_1()
                    .border_color(theme::border())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(6.)).rounded_full().bg(moss))
                            .child(mono(10.).text_color(theme::text_dim()).child("other.place — tuner")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .child(mono(13.).text_color(theme::accent_ink()).child("ch"))
                            .child(widgets::display_text(if self.channel_no > 0 { format!("{:02}", self.channel_no) } else { "--".into() }, 64.).text_color(ink)),
                    )
                    .child(
                        mono(12.)
                            .flex()
                            .text_color(theme::text_muted())
                            .child(div().text_color(theme::accent_ink()).child("› "))
                            .child(if who.is_empty() { "finding a room".to_string() } else { format!("dropping in on {who}") })
                            .child(div().text_color(if cursor { ink } else { gpui::transparent_black() }).child("_")),
                    ),
            )
        };

        let screen = div()
            .id("tv-screen")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(gpui::black())
            .when(self.pip.is_none(), |d| d.child(self.player.clone()))
            .when(self.pip.is_some(), |d| {
                d.child(
                    div().absolute().inset_0().flex().items_center().justify_center().child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_3()
                            .px_6()
                            .py_5()
                            .rounded(theme::radius_md())
                            .bg(theme::surface())
                            .border(px(theme::border_w()))
                            .border_color(theme::border())
                            .child(widgets::icon("pip").size_6().text_color(theme::text()))
                            .child(widgets::display_text("Playing in picture in picture", 16.).text_color(theme::text()))
                            .child(widgets::button("tv-pip-back", "Bring it back", widgets::ButtonStyle::Primary, {
                                let this = cx.entity();
                                move |_, _, cx| this.update(cx, |t, cx| t.exit_pip(cx))
                            })),
                    ),
                )
            })
            .when(static_on && self.pip.is_none(), |d| d.child(noise_canvas).child(rings).child(readout))
            .when(osd && self.channel_no > 0 && self.pip.is_none(), |d| {
                d.child(div().absolute().top_5().right_5().child(channel_tag(self.channel_no, true)))
            })
            .when_some(current.clone().filter(|_| lower_third && !static_on && self.pip.is_none()), |d, s| {
                d.child(
                    div()
                        .absolute()
                        .left_5()
                        .bottom(px(72.))
                        .max_w(gpui::relative(0.6))
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_4()
                        .py_3()
                        .bg(theme::bg())
                        .border_1()
                        .border_color(theme::border())
                        .border_l_2()
                        .child(widgets::live_avatar(s.avatar.clone(), px(40.), true))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .gap_0p5()
                                .child(widgets::display_name(&s.display_name, 16.).text_color(theme::text()))
                                .child(widgets::fit_text("title", s.title.clone(), 1).text_sm().text_color(theme::text_muted()))
                                .child(
                                    div()
                                        .flex()
                                        .gap_2()
                                        .child(widgets::link_chip(s.game.clone()))
                                        .child(widgets::chip(format!("{} watching", widgets::format_count(s.viewers)))),
                                ),
                        ),
                )
            })
            .when(self.loading && current.is_none(), |d| d.child(screen_message("Tuning…", None)))
            .when_some(self.error.clone().filter(|_| !self.loading), |d, e| d.child(screen_message("No signal", Some(e))));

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

impl TvPage {
    fn channel_links(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mono = |size: f32| div().font_family(theme::mono_font()).text_size(px(size));
        let link = |id: &'static str, text: &'static str| {
            mono(11.)
                .id(id)
                .flex_none()
                .whitespace_nowrap()
                .cursor_pointer()
                .text_color(theme::text_muted())
                .hover(|s| s.text_color(theme::text()))
                .child(text)
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2p5()
            .child(div().size(px(6.)).flex_none().rounded_full().bg(theme::accent()))
            .child(
                mono(11.)
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(theme::text())
                    .child(if self.channel_no > 0 { format!("ch {:02}", self.channel_no) } else { "ch --".into() }),
            )
            .child(
                link("tv-prev", "← last")
                    .on_click(cx.listener(|this, _, window, cx| this.prev(window, cx)))
                    .tooltip(|_, cx| Tooltip::view("Previous channel (B)", cx)),
            )
            .child(
                link("tv-next", "next →")
                    .text_color(theme::accent_ink())
                    .on_click(cx.listener(|this, _, window, cx| this.flip(window, cx)))
                    .tooltip(|_, cx| Tooltip::view("Next channel (N)", cx)),
            )
    }

    fn category_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mono = |size: f32| div().font_family(theme::mono_font()).text_size(px(size));
        let row = |id: (&'static str, usize)| {
            mono(11.)
                .id(id)
                .flex()
                .items_center()
                .gap_2()
                .h(px(26.))
                .px_2()
                .cursor_pointer()
                .hover(|s| s.bg(theme::hover()))
        };
        let query_empty = self.cat_input.as_ref().is_none_or(|(i, _)| i.read(cx).text().trim().is_empty());
        let mut rows: Vec<AnyElement> = Vec::new();
        rows.push(
            row(("tv-cat-surprise", 0))
                .text_color(theme::accent_ink())
                .child("↻ surprise me")
                .child(div().flex_1())
                .child(mono(10.).text_color(theme::text_dim()).child("a random one"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_category_picker(window, cx);
                    this.pick_category(None, window, cx);
                }))
                .into_any_element(),
        );
        for (i, (name, viewers)) in self.cat_results.iter().take(8).enumerate() {
            let pick = name.clone();
            rows.push(
                row(("tv-cat-result", i))
                    .text_color(theme::text())
                    .child(widgets::fit_text("tv-cat-name", name.to_lowercase(), 1).flex_1().min_w_0())
                    .child(mono(10.).flex_none().text_color(theme::text_dim()).child(widgets::format_count(*viewers)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_category_picker(window, cx);
                        this.pick_category(Some(pick.clone()), window, cx);
                    }))
                    .into_any_element(),
            );
        }
        let note = if query_empty {
            None
        } else if self.cat_searching && self.cat_results.is_empty() {
            Some("looking…")
        } else if self.cat_results.is_empty() {
            Some("nothing live by that name")
        } else {
            None
        };
        let input = self.cat_input.as_ref().map(|(i, _)| i.clone());
        let menu = div()
            .id("tv-cat-menu")
            .occlude()
            .w(px(280.))
            .flex()
            .flex_col()
            .bg(theme::surface_2())
            .border_1()
            .border_color(theme::border())
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                crate::clicks::dismissed("tv-category");
                this.close_category_picker(window, cx);
            }))
            .when_some(input, |d, input| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .h(px(34.))
                        .border_b_1()
                        .border_color(theme::border())
                        .child(icon("search").size(px(12.)).text_color(theme::text_dim()))
                        .child(text_field(&input, window, cx).flex_1().h(px(26.)).font_family(theme::mono_font()).text_size(px(12.))),
                )
            })
            .child(div().flex().flex_col().py_1().children(rows))
            .when_some(note, |d, n| d.child(mono(10.5).px_2().pb_2().text_color(theme::text_dim()).child(n)));
        div()
            .absolute()
            .top_0()
            .left_0()
            .child(deferred(anchored().anchor(gpui::Anchor::BottomLeft).snap_to_window_with_margin(px(8.)).child(div().mb_1p5().child(menu))).with_priority(1))
            .into_any_element()
    }

    fn render_bars(&self, current: Option<StreamCard>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let progress = self.flip_at.map(|at| {
            let total = self.interval.max(1) as f32;
            let left = at.saturating_duration_since(Instant::now()).as_secs_f32();
            ((total - left) / total).clamp(0., 1.)
        });
        let info = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_x_4()
            .gap_y_2()
            .px_4()
            .py_2p5()
            .bg(theme::surface())
            .border_t_1()
            .border_color(theme::border())
            .when_some(current.clone(), |d, s| {
                let login = s.login.clone();
                let profile = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| nav::navigate(cx, NavRequest::Profile(login.clone()));
                let game = s.game.clone();
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_4()
                        .flex_1()
                        .min_w(px(240.))
                        .child(
                            div()
                                .id("tv-avatar")
                                .flex_none()
                                .cursor_pointer()
                                .child(widgets::live_avatar(s.avatar.clone(), px(46.), true))
                                .on_click(profile.clone()),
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
                                .id("tv-name")
                                .cursor_pointer()
                                .child(widgets::display_name(&s.display_name, 14.).text_color(theme::text()))
                                .hover(|st| st.opacity(0.8))
                                .on_click(profile),
                        )
                        .child(widgets::fit_text("title", s.title.clone(), 1).text_sm().text_color(theme::text()))
                        .when(!game.is_empty(), |d| {
                            let g = game.clone();
                            d.child(
                                div().flex().child(
                                    div()
                                        .id("tv-game")
                                        .cursor_pointer()
                                        .child(widgets::link_chip(game.clone()))
                                        .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Category(g.clone()))),
                                ),
                            )
                        }),
                        ),
                )
            })
            .when(current.is_none(), |d| d.child(div().flex_1()))
            .when_some(current, |d, s| {
                let login = s.login.clone();
                let info = WatchInfo { channel_name: s.display_name.clone(), title: s.title.clone(), game: s.game.clone(), ..WatchInfo::live(&s.login) };
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .min_w_0()
                        .items_center()
                        .gap_x_4()
                        .gap_y_2()
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .h(px(40.))
                                .child(widgets::figure("watching", widgets::format_count(s.viewers), Some(theme::live()), false))
                                .when(!s.started_at.is_empty(), |d| d.child(widgets::figure("live for", widgets::uptime(&s.started_at), None, true))),
                        )
                        .child(crate::notify::bell("tv-bell", &login, &s.display_name, cx))
                        .child(widgets::button("tv-profile", "Channel", widgets::ButtonStyle::Secondary, move |_, _, cx| {
                            nav::navigate(cx, NavRequest::Profile(login.clone()))
                        }))
                        .child(widgets::button("tv-watch", "Watch this", widgets::ButtonStyle::Primary, move |_, _, cx| {
                            nav::navigate(cx, NavRequest::Watch(info.clone()))
                        })),
                )
            });

        let this = cx.entity();
        let modes = [(TvMode::Top, "top", "top 100"), (TvMode::Anything, "anything", "anything"), (TvMode::Category, "category", "one category"), (TvMode::NoPixel, "nopixel", "nopixel")];
        let current = modes.iter().find(|m| m.0 == self.mode).map_or("top", |m| m.1);
        let mode_select = Select::new(
            "tv-mode",
            modes.iter().map(|(_, v, l)| (SharedString::from(*v), SharedString::from(*l))).collect(),
            current,
            move |v, window, cx| {
                let mode = modes.iter().find(|m| m.1 == v.as_ref()).map_or(TvMode::Top, |m| m.0);
                this.update(cx, |p, cx| p.set_mode(mode, window, cx))
            },
        )
        .compact();
        let mode_tabs = div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().font_family(theme::mono_font()).text_size(px(10.5)).text_color(theme::text_dim()).child("surfing"))
            .child(mode_select);
        let this = cx.entity();
        let intervals: Vec<(SharedString, SharedString)> = [("20", "every 20s"), ("45", "every 45s"), ("90", "every 90s"), ("0", "by hand")]
            .iter()
            .map(|(v, l)| (SharedString::from(*v), SharedString::from(*l)))
            .collect();
        let interval_select = Select::new("tv-interval", intervals, self.interval.to_string(), move |v, window, cx| {
            this.update(cx, |p, cx| {
                p.interval = v.parse().unwrap_or(45);
                p.schedule_flip(window, cx);
                cx.notify();
            })
        })
        .compact();
        let can_pause = self.interval > 0;
        let mono = |size: f32| div().font_family(theme::mono_font()).text_size(px(size));

        let category_picker = (self.mode == TvMode::Category).then(|| {
            let now = self.category.clone().unwrap_or_else(|| "…".into()).to_lowercase();
            let trigger = mono(11.)
                .id("tv-category")
                .flex()
                .items_center()
                .gap_1()
                .h(px(22.))
                .px_1p5()
                .min_w_0()
                .font_weight(gpui::FontWeight::BOLD)
                .cursor_pointer()
                .text_color(theme::text())
                .border_1()
                .border_color(if self.cat_open { theme::border() } else { gpui::transparent_black() })
                .when(self.cat_open, |d| d.bg(theme::surface()))
                .hover(|s| s.border_color(theme::border()).bg(theme::surface()))
                .child(widgets::fit_quiet(now.clone()).min_w_0())
                .child(icon("search").size(px(11.)).text_color(theme::text_muted()))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.cat_open {
                        this.close_category_picker(window, cx);
                    } else if !crate::clicks::just_dismissed("tv-category") {
                        this.open_category_picker(window, cx);
                    }
                }))
                .tooltip(move |_, cx| Tooltip::with_subtitle("Change category", now.clone(), cx));
            let popup = self.cat_open.then(|| self.category_menu(window, cx));
            div()
                .flex()
                .items_center()
                .gap_1()
                .min_w_0()
                .flex_shrink_1()
                .child(mono(10.5).flex_none().text_color(theme::text_dim()).child("in"))
                .child(div().relative().min_w_0().child(trigger).children(popup))

        });

        let countdown_text = match self.flip_at {
            Some(at) => format!("next {}", widgets::format_duration(at.saturating_duration_since(Instant::now()).as_secs_f64().ceil())),
            None if self.interval == 0 => "by hand".into(),
            None => "paused".into(),
        };
        let auto = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .when(can_pause, |d| {
                d.child(
                    mono(11.)
                        .id("tv-auto")
                        .size(px(22.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_1()
                        .border_color(theme::border())
                        .cursor_pointer()
                        .text_color(theme::text_muted())
                        .hover(|s| s.text_color(theme::text()).bg(theme::surface()))
                        .child(icon(if self.auto_paused { "play" } else { "pause" }).size(px(11.)))
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_auto(window, cx)))
                        .tooltip(|_, cx| Tooltip::view("Pause / resume auto-flip (A)", cx)),
                )
            })
            .child(mono(11.).w(px(64.)).text_color(theme::text_muted()).whitespace_nowrap().child(countdown_text))
            .child(interval_select);

        let tuner = div()
            .flex()
            .flex_none()
            .flex_col()
            .bg(theme::surface_2())
            .border_t_1()
            .border_color(theme::border())
            .child(
                div().h(px(2.)).w_full().bg(theme::well()).when_some(progress, |d, p| d.child(div().h_full().w(gpui::relative(p)).bg(theme::accent()))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_x_3()
                    .gap_y_1p5()
                    .px_4()
                    .py_1p5()
                    .min_h(px(36.))
                    .min_w_0()
                    .child(self.channel_links(cx))
                    .child(div().w(px(1.)).h(px(16.)).flex_none().bg(theme::border()))
                    .child(div().flex_none().child(mode_tabs))
                    .children(category_picker)
                    .when(super::cards::page_at_least(760.), |d| {
                        d.child(
                            mono(10.)
                                .flex_1()
                                .flex_basis(px(0.))
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .flex()
                                .justify_end()
                                .text_color(theme::text_dim())
                                .child("n/b channel · a auto · t theater · f fullscreen · p pip"),
                        )
                    })
                    .child(auto),
            );

        vec![info.into_any_element(), tuner.into_any_element()]
    }
}
