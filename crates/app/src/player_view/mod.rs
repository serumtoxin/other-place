mod console;
mod fullscreen;
mod hud;
mod surface;

pub use console::ConsoleView;
pub(crate) use fullscreen::FullscreenSync;

use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, App, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyBinding, MouseButton, ParentElement, Render, RenderImage,
    StatefulInteractiveElement, Styled, Task, WeakEntity, Window, actions, div, prelude::*, px,
};
use player::{PlaybackState, Player, PlayerOptions, Source, Status};

use crate::state::AppState;
use crate::theme;
use crate::userdata::{HistoryEntry, HistoryKind};

use console::console_height;
use surface::CurrentFrame;

actions!(
    player,
    [
        TogglePause,
        ToggleFullscreen,
        ToggleMute,
        SeekForward,
        SeekBack,
        VolumeUp,
        VolumeDown,
        ExitFullscreen,
        ToggleTheater,
        TogglePip,
        ToggleOverlayChat
    ]
);

pub fn bind_keys(cx: &mut App) {
    let ctx = Some("Player && !TextInput");
    cx.bind_keys([
        KeyBinding::new("space", TogglePause, ctx),
        KeyBinding::new("k", TogglePause, ctx),
        KeyBinding::new("f", ToggleFullscreen, ctx),
        KeyBinding::new("m", ToggleMute, ctx),
        KeyBinding::new("right", SeekForward, ctx),
        KeyBinding::new("l", SeekForward, ctx),
        KeyBinding::new("left", SeekBack, ctx),
        KeyBinding::new("j", SeekBack, ctx),
        KeyBinding::new("up", VolumeUp, ctx),
        KeyBinding::new("down", VolumeDown, ctx),
        KeyBinding::new("escape", ExitFullscreen, ctx),
        KeyBinding::new("t", ToggleTheater, ctx),
        KeyBinding::new("p", TogglePip, ctx),
        KeyBinding::new("c", ToggleOverlayChat, ctx),
    ]);
}

#[derive(Clone, Debug, PartialEq)]
pub struct WatchInfo {
    pub kind: HistoryKind,
    pub id: String,
    pub channel_login: String,
    pub channel_name: String,
    pub channel_id: Option<String>,
    pub title: String,
    pub game: String,
    pub thumbnail: String,
    pub start: f64,
}

impl WatchInfo {
    pub fn source(&self) -> Source {
        match self.kind {
            HistoryKind::Stream => Source::Live { channel: self.id.clone() },
            HistoryKind::Vod => Source::Vod { id: self.id.clone(), start: self.start },
            HistoryKind::Clip => Source::Clip { slug: self.id.clone(), start: self.start },
        }
    }

    pub fn live(login: &str) -> Self {
        Self {
            kind: HistoryKind::Stream,
            id: login.to_lowercase(),
            channel_login: login.to_lowercase(),
            channel_name: login.to_string(),
            channel_id: None,
            title: String::new(),
            game: String::new(),
            thumbnail: String::new(),
            start: 0.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlayerEvent {
    ToggleFullscreen,
    ExitFullscreen,
    ToggleTheater,
    TogglePip,
    ToggleOverlayChat,
}

pub struct PlayerView {
    console_view: Entity<ConsoleView>,
    pub console: bool,
    pub persist_settings: bool,
    pub compact: bool,
    pub in_pip: bool,
    pub overlay_chat: Option<bool>,
    console_overlay: bool,
    controls_hovered: bool,
    screen_hovered: bool,
    cursor_hidden: bool,
    player: Arc<Player>,
    info: Option<WatchInfo>,
    frame: Option<CurrentFrame>,
    retired: VecDeque<Arc<RenderImage>>,
    video_double: bool,
    status: Status,
    last_activity: Instant,
    quality_open: bool,
    mute_warning_dismissed: bool,
    last_history_save: Instant,
    presented: u64,
    last_log: Instant,
    wake: Option<Task<()>>,
    watching_refresh: Option<(AnyWindowHandle, Rc<Cell<bool>>)>,
    focus: FocusHandle,
    app_state: Entity<AppState>,
    status_task: Option<Task<()>>,
}

impl EventEmitter<PlayerEvent> for PlayerView {}

impl Focusable for PlayerView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PlayerView {
    pub(super) fn grab_focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    pub fn new(cx: &mut Context<Self>) -> Self {
        let app_state = AppState::global(cx);
        let ps = app_state.read(cx).settings.player.clone();
        let player = Arc::new(Player::new(PlayerOptions {
            adblock: ps.adblock,
            low_latency: ps.low_latency,
            volume: ps.volume,
            auth: app_state.read(cx).playback_auth(),
        }));
        player.set_muted(ps.muted);
        player.set_preferred_quality(ps.quality.clone());
        let status = player.status();
        let weak = cx.weak_entity();
        let console_player = player.clone();
        let console_view = cx.new(|cx| ConsoleView::new(weak, console_player, cx));
        Self {
            console_view,
            console: true,
            persist_settings: true,
            compact: false,
            in_pip: false,
            overlay_chat: None,
            console_overlay: false,
            controls_hovered: false,
            screen_hovered: false,
            cursor_hidden: false,
            player,
            info: None,
            frame: None,
            retired: VecDeque::new(),
            video_double: false,
            status,
            last_activity: Instant::now(),
            quality_open: false,
            mute_warning_dismissed: false,
            last_history_save: Instant::now(),
            presented: 0,
            last_log: Instant::now(),
            wake: None,
            watching_refresh: None,
            focus: cx.focus_handle(),
            app_state,
            status_task: None,
        }
    }

    pub fn set_console_overlay(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.console_overlay != on {
            self.console_overlay = on;
            self.controls_hovered = false;
            self.console_view.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    pub fn player(&self) -> Arc<Player> {
        self.player.clone()
    }

    pub fn info(&self) -> Option<&WatchInfo> {
        self.info.as_ref()
    }

    pub fn open(&mut self, info: WatchInfo, cx: &mut Context<Self>) {
        self.save_position(cx);
        let ps = self.app_state.read(cx).settings.player.clone();
        self.player.set_options(PlayerOptions {
            adblock: ps.adblock,
            low_latency: ps.low_latency,
            volume: ps.volume,
            auth: self.app_state.read(cx).playback_auth(),
        });
        self.player.set_preferred_quality(ps.quality.clone());
        if self.persist_settings {
            self.player.set_muted(ps.muted);
        }
        self.player.open(info.source());
        if self.status_task.is_none() {
            self.status_task = Some(Self::status_ticker(cx));
        }
        self.frame = None;
        self.app_state.update(cx, |s, cx| {
            s.record_history(
                HistoryEntry {
                    kind: info.kind,
                    id: info.id.clone(),
                    channel_login: info.channel_login.clone(),
                    channel_name: info.channel_name.clone(),
                    title: info.title.clone(),
                    thumbnail: info.thumbnail.clone(),
                    game: info.game.clone(),
                    watched_at: chrono::Utc::now().timestamp(),
                    position: info.start,
                    duration: None,
                    watched_until: None,
                },
                cx,
            )
        });
        self.info = Some(info);
        self.mute_warning_dismissed = false;
        self.last_activity = Instant::now();
        cx.notify();
    }

    pub fn update_info(&mut self, f: impl FnOnce(&mut WatchInfo), cx: &mut Context<Self>) {
        if let Some(info) = self.info.as_mut() {
            f(info);
            cx.notify();
        }
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.save_position(cx);
        self.player.stop();
        self.status_task = None;
        self.info = None;
        self.mute_warning_dismissed = false;
        self.frame = None;
        cx.notify();
    }

    fn status_ticker(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this: WeakEntity<PlayerView>, cx| loop {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            if this
                .update(cx, |this, cx| {
                    this.player.maintain_live_edge();
                    if !matches!(this.status.state, PlaybackState::Playing | PlaybackState::Loading | PlaybackState::Buffering) {
                        cx.notify();
                    }
                    if this.console {
                        this.console_view.update(cx, |_, cx| cx.notify());
                    }
                })
                .is_err()
            {
                break;
            }
        })
    }

    fn save_position(&mut self, cx: &mut Context<Self>) {
        let Some(info) = self.info.as_ref() else { return };
        if info.kind == HistoryKind::Stream {
            return;
        }
        let status = self.player.status();
        if status.position > 0.0 {
            let (kind, id) = (info.kind, info.id.clone());
            self.app_state.update(cx, |s, cx| {
                s.update_history_position(kind, &id, status.position, status.duration, cx)
            });
        }
        self.last_history_save = Instant::now();
    }

    fn toggle_pause(&mut self, _: &TogglePause, _: &mut Window, cx: &mut Context<Self>) {
        self.player.toggle_pause();
        self.poke(cx);
    }

    fn toggle_fullscreen(&mut self, _: &ToggleFullscreen, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(PlayerEvent::ToggleFullscreen);
    }

    fn exit_fullscreen(&mut self, _: &ExitFullscreen, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(PlayerEvent::ExitFullscreen);
    }

    fn toggle_theater(&mut self, _: &ToggleTheater, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(PlayerEvent::ToggleTheater);
    }

    fn toggle_pip(&mut self, _: &TogglePip, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(PlayerEvent::TogglePip);
    }

    fn toggle_mute(&mut self, _: &ToggleMute, _: &mut Window, cx: &mut Context<Self>) {
        self.set_muted(!self.status.muted, cx);
    }

    fn seek_forward(&mut self, _: &SeekForward, _: &mut Window, cx: &mut Context<Self>) {
        self.player.seek_relative(10.0);
        self.poke(cx);
    }

    fn seek_back(&mut self, _: &SeekBack, _: &mut Window, cx: &mut Context<Self>) {
        self.player.seek_relative(-10.0);
        self.poke(cx);
    }

    fn volume_up(&mut self, _: &VolumeUp, _: &mut Window, cx: &mut Context<Self>) {
        self.set_volume((self.status.volume + 0.05).min(1.0), cx);
    }

    fn volume_down(&mut self, _: &VolumeDown, _: &mut Window, cx: &mut Context<Self>) {
        self.set_volume((self.status.volume - 0.05).max(0.0), cx);
    }

    fn set_volume(&mut self, v: f32, cx: &mut Context<Self>) {
        self.player.set_volume(v);
        if v > 0.0 && self.status.muted {
            self.player.set_muted(false);
        }
        if self.persist_settings {
            self.app_state.update(cx, |s, cx| {
                s.update_settings(cx, |st| {
                    st.player.volume = v;
                    if v > 0.0 {
                        st.player.muted = false;
                    }
                })
            });
        }
        self.poke(cx);
    }

    pub fn set_muted(&mut self, muted: bool, cx: &mut Context<Self>) {
        self.player.set_muted(muted);
        if self.persist_settings {
            self.app_state.update(cx, |s, cx| s.update_settings(cx, |st| st.player.muted = muted));
        }
        cx.notify();
    }

    fn set_quality(&mut self, q: &str, cx: &mut Context<Self>) {
        self.player.set_quality(q);
        let base = q.split_whitespace().next().unwrap_or(q).to_string();
        if self.persist_settings {
            self.app_state.update(cx, |s, cx| s.update_settings(cx, |st| st.player.quality = Some(base)));
        }
        self.quality_open = false;
        self.poke(cx);
    }

    pub fn controls_shown(&self) -> bool {
        self.last_activity.elapsed() < Duration::from_secs(3)
            || !matches!(self.status.state, PlaybackState::Playing)
            || self.quality_open
            || self.controls_hovered
    }

    fn poke(&mut self, cx: &mut Context<Self>) {
        self.last_activity = Instant::now();
        cx.notify();
    }
}

impl Render for PlayerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.pull_frame(window);
        let normalize = match self.app_state.read(cx).settings.player.normalize.as_str() {
            "light" => 1,
            "strong" => 2,
            _ => 0,
        };
        self.player.set_normalize(normalize);
        let prev_state = self.status.state;
        self.status = self.player.status();
        let s = self.status.clone();
        if s.state != prev_state {
            log::info!("player state: {:?} {:?}", s.state, s.error);
        }
        if self.last_log.elapsed() > Duration::from_secs(5) && self.info.is_some() {
            log::debug!(
                "player: presented {:.1} fps, {:?}, {:?}, buffer {:.1}s, latency {:?}, dropped {}",
                self.presented as f64 / self.last_log.elapsed().as_secs_f64(),
                s.quality,
                s.video_size,
                s.buffered,
                s.latency,
                s.dropped_frames
            );
            self.presented = 0;
            self.last_log = Instant::now();
        }
        let active = matches!(s.state, PlaybackState::Playing | PlaybackState::Loading | PlaybackState::Buffering);
        if active && self.info.is_some() {
            self.schedule_redraw(window, cx);
        }
        if self.last_history_save.elapsed() > Duration::from_secs(5) && s.state == PlaybackState::Playing {
            self.save_position(cx);
        }
        let show_controls = self.controls_shown();
        let show_stats = self.app_state.read(cx).settings.player.show_stats;

        let overlay_text: Option<String> = match s.state {
            PlaybackState::Loading => Some("Loading…".into()),
            PlaybackState::Buffering => Some("Buffering…".into()),
            PlaybackState::Error => Some(s.error.clone().unwrap_or_else(|| "Playback error".into())),
            PlaybackState::Ended => Some(if s.is_live {
                "Stream ended".into()
            } else {
                "Ended — press play to watch again".into()
            }),
            PlaybackState::Idle if self.info.is_none() => Some("Nothing playing".into()),
            _ => None,
        };

        let audio_only = s.quality.as_deref().is_some_and(|q| q.to_lowercase().contains("audio"));
        if audio_only {
            self.frame = None;
        }
        let video = self.video_surface(audio_only, theme::video_bg());

        let docked = self.console && !self.console_overlay;
        let floating = self.console && self.console_overlay;
        let banner_top_inset = !docked && show_controls && self.info.is_some();
        let show_muted_warning = !s.is_live
            && !s.muted_segments.is_empty()
            && !self.mute_warning_dismissed
            && !self.compact
            && !self.in_pip
            && !show_stats
            && s.state != PlaybackState::Error;
        if self.screen_hovered && !show_controls && !docked && window.is_window_active() {
            if !self.cursor_hidden {
                self.cursor_hidden = true;
                cx.hide_cursor_until_mouse_moves();
            }
        } else {
            self.cursor_hidden = false;
        }
        let screen = theme::on_video(|| {
            div()
                .id("screen")
                .relative()
                .flex_1()
                .min_h_0()
                .bg(theme::video_bg())
                .overflow_hidden()
                .on_hover(cx.listener(|this, hovered: &bool, _, _| {
                    this.screen_hovered = *hovered;
                    if !hovered {
                        this.cursor_hidden = false;
                    }
                }))
                .on_mouse_move(cx.listener(|this, _, _, cx| {
                    this.cursor_hidden = false;
                    if this.last_activity.elapsed() > Duration::from_millis(200) {
                        this.poke(cx);
                    }
                }))
                .child(
                    div()
                        .id("video-area")
                        .absolute()
                        .inset_0()
                        .child(video)
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                            window.focus(&this.focus, cx);
                            this.video_double = crate::clicks::double_on("video");
                        }))
                        .on_click(cx.listener(|this, _: &gpui::ClickEvent, window, cx| {
                            if this.video_double {
                                this.toggle_fullscreen(&ToggleFullscreen, window, cx);
                            }
                        })),
                )
                .when(audio_only && s.state != PlaybackState::Error, |d| d.child(self.render_audio_only(&s, cx)))
                .when_some(overlay_text, |d, text| {
                    d.child(self.render_status_overlay(text, s.state == PlaybackState::Error, cx))
                })
                .when(show_stats, |d| d.child(self.render_stats_overlay(&s)))
                .when(show_muted_warning, |d| d.child(self.render_muted_warning(&s, banner_top_inset, cx)))
                .when(show_controls && !docked && self.info.is_some(), |d| {
                    d.when(!floating, |d| d.child(self.render_title_bar(show_stats)))
                        .child(self.render_controls_overlay(floating, cx))
                })
        });

        div()
            .id("player")
            .key_context("Player")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::toggle_pause))
            .on_action(cx.listener(Self::toggle_fullscreen))
            .on_action(cx.listener(Self::exit_fullscreen))
            .on_action(cx.listener(Self::toggle_theater))
            .on_action(cx.listener(Self::toggle_pip))
            .on_action(cx.listener(|_, _: &ToggleOverlayChat, _, cx| cx.emit(PlayerEvent::ToggleOverlayChat)))
            .on_action(cx.listener(Self::toggle_mute))
            .on_action(cx.listener(Self::seek_forward))
            .on_action(cx.listener(Self::seek_back))
            .on_action(cx.listener(Self::volume_up))
            .on_action(cx.listener(Self::volume_down))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::video_bg())
            .child(theme::video_layer(screen))
            .when(docked && self.info.is_some(), |d| {
                d.child(
                    gpui::AnyView::from(self.console_view.clone())
                        .cached(gpui::StyleRefinement::default().w_full().h(px(console_height())).flex_none()),
                )
            })
    }
}

impl Drop for PlayerView {
    fn drop(&mut self) {
        self.player.stop();
    }
}
