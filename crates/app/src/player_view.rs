use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, Context, Corners, Element, ElementId,
    Entity, EventEmitter, FocusHandle, Focusable, FontWeight, GlobalElementId, InteractiveElement,
    IntoElement, KeyBinding, LayoutId, MouseButton, ParentElement, Pixels, Render, RenderImage,
    SharedString, StatefulInteractiveElement, Style, Styled, Task, WeakEntity, Window, actions,
    div, point, prelude::*, px, relative, size,
};
use player::{PlaybackState, Player, PlayerOptions, Source, Status};

use crate::state::AppState;
use crate::theme;
use crate::userdata::{HistoryEntry, HistoryKind};
use crate::widgets::{self, Select, Slider, Tooltip, icon};

actions!(player, [TogglePause, ToggleFullscreen, ToggleMute, SeekForward, SeekBack, VolumeUp, VolumeDown, ExitFullscreen, ToggleTheater, TogglePip, ToggleOverlayChat]);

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

enum FrameImage {
    Atlas { image: Arc<RenderImage>, buffer: (u32, u32) },
    #[cfg(target_os = "macos")]
    Surface(objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>),
    #[cfg(target_os = "windows")]
    D3d11(gpui::SharedNv12Texture),
    #[cfg(target_os = "linux")]
    Dmabuf(gpui::DmabufNv12),
}

struct CurrentFrame {
    image: FrameImage,
    visible: (u32, u32),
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

    fn schedule_redraw(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.player.next_frame_in().is_none() {
            if let Some((_, running)) = self.watching_refresh.take() {
                running.set(false);
            }
            self.wake = Some(cx.spawn(async move |this: WeakEntity<PlayerView>, cx| {
                cx.background_executor().timer(Duration::from_millis(10)).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            }));
            return;
        }
        self.wake = None;
        let here = window.window_handle();
        if let Some((on, running)) = &self.watching_refresh {
            if *on == here && running.get() {
                return;
            }
            running.set(false);
        }
        fn at_next_refresh(window: &Window, player: Arc<Player>, watching: Rc<Cell<bool>>, view: gpui::EntityId) {
            window.on_next_frame(move |window, cx| {
                if !watching.get() {
                    return;
                }
                player.displaying();
                match player.next_frame_in() {
                    Some(d) if d > Duration::from_millis(4) => at_next_refresh(window, player, watching, view),
                    _ => {
                        watching.set(false);
                        cx.notify(view);
                    }
                }
            });
        }
        let running = Rc::new(Cell::new(true));
        self.watching_refresh = Some((here, running.clone()));
        at_next_refresh(window, self.player.clone(), running, cx.entity_id());
    }

    fn pull_frame(&mut self, window: &mut Window) {
        self.player.set_gpu_frames(if window.gpu_frames_failed() { None } else { window.gpu_frame_device() });
        if let Some(f) = self.player.poll_frame() {
            self.presented += 1;
            let image = match f.data {
                player::FrameData::Bgra { buffer_width, buffer_height, bgra } => {
                    let Some(buf) = image::RgbaImage::from_raw(buffer_width, buffer_height, bgra) else { return };
                    FrameImage::Atlas {
                        image: Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(buf)])),
                        buffer: (buffer_width, buffer_height),
                    }
                }
                #[cfg(target_os = "macos")]
                player::FrameData::Surface(pb) => {
                    use core_foundation::base::TCFType;
                    let raw = pb.0.as_concrete_TypeRef();
                    let ptr = std::ptr::NonNull::new(raw.cast::<objc2_core_video::CVPixelBuffer>())
                        .expect("valid CVPixelBuffer");
                    // SAFETY: `pb.0` owns one +1 CoreFoundation retain; forgetting it
                    // transfers ownership directly to `CFRetained`.
                    std::mem::forget(pb);
                    FrameImage::Surface(unsafe { objc2_core_foundation::CFRetained::from_raw(ptr) })
                }
                #[cfg(target_os = "windows")]
                player::FrameData::Surface(frame) => FrameImage::D3d11(gpui::SharedNv12Texture {
                    id: frame.id(),
                    handle: frame.handle(),
                    size: frame.size(),
                    visible: frame.visible(),
                    bt709: frame.bt709(),
                    owner: Arc::new(frame),
                }),
                #[cfg(target_os = "linux")]
                player::FrameData::Surface(frame) => {
                    let d = &frame.dmabuf;
                    let plane = |i: usize| gpui::DmabufNv12Plane {
                        fd: std::os::fd::AsRawFd::as_raw_fd(&d.fd(i)),
                        offset: d.planes[i].offset,
                        pitch: d.planes[i].pitch,
                        modifier: d.planes[i].modifier,
                    };
                    let [x, y, w, h] = frame.crop;
                    FrameImage::Dmabuf(gpui::DmabufNv12 {
                        id: d.id,
                        size: (d.width, d.height),
                        visible: (x, y, w, h),
                        planes: [plane(0), plane(1)],
                        bt709: frame.bt709,
                        owner: frame.dmabuf.clone(),
                    })
                }
            };
            if let Some(old) = self.frame.replace(CurrentFrame { image, visible: (f.width, f.height) }) {
                if let FrameImage::Atlas { image, .. } = old.image {
                    self.retired.push_back(image);
                }
            }
        }
        while self.retired.len() > 1 {
            if let Some(old) = self.retired.pop_front() {
                window.drop_image(old).ok();
            }
        }
    }

    fn render_controls(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.status.clone();
        let playing = matches!(s.state, PlaybackState::Playing | PlaybackState::Buffering | PlaybackState::Loading);
        let is_fullscreen_icon = "maximize";
        let position_text = if s.is_live {
            None
        } else {
            Some(format!(
                "{} / {}",
                widgets::format_duration(s.position),
                s.duration.map(widgets::format_duration).unwrap_or_else(|| "--:--".into())
            ))
        };

        let seek_bar = (!s.is_live).then(|| {
            let dur = s.duration.unwrap_or(0.0).max(1.0);
            let player = self.player.clone();
            div().px_3().child(
                Slider::new("seek", s.position as f32, 0.0, dur as f32, move |v, _, _| {
                    player.seek(v as f64);
                })
                .scrub(|v| widgets::format_duration(v as f64)),
            )
        });

        let qualities = quality_options(&s.qualities);
        let current_q = s.quality.clone().unwrap_or_default();
        let this = cx.entity();

        div()
            .pt_8()
            .pb_1()
            .bg(gpui::linear_gradient(
                0.,
                gpui::linear_color_stop(gpui::rgba(0x000000d9), 0.),
                gpui::linear_color_stop(gpui::rgba(0x00000000), 1.),
            ))
            .flex()
            .flex_col()
            .gap_1()
            .children(seek_bar)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .child(
                        widgets::icon_button("play", if playing { "pause" } else { "play" }, cx.listener(|this, _, w, cx| this.toggle_pause(&TogglePause, w, cx)))
                            .tooltip(|_, cx| Tooltip::view("Play/Pause (Space)", cx)),
                    )
                    .child(
                        widgets::icon_button("mute", if s.muted || s.volume == 0.0 { "volume-x" } else { "volume" }, cx.listener(|this, _, w, cx| this.toggle_mute(&ToggleMute, w, cx)))
                            .tooltip(|_, cx| Tooltip::view("Mute (M)", cx)),
                    )
                    .child(
                        Slider::new("volume", if s.muted { 0.0 } else { s.volume }, 0.0, 1.0, {
                            let this = this.clone();
                            move |v, _, cx| this.update(cx, |p, cx| p.set_volume(v, cx))
                        })
                        .width(px(90.)),
                    )
                    .when(s.is_live, |d| {
                        d.child(
                            div()
                                .ml_2()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(widgets::live_badge())
                                .when_some(s.latency, |d, l| {
                                    d.child(div().text_xs().text_color(theme::text_muted()).child(format!("{l:.1}s delay")))
                                }),
                        )
                    })
                    .when_some(position_text, |d, t| d.child(div().ml_2().text_xs().text_color(theme::text()).child(t)))
                    .child(div().flex_1())
                    .when(s.ads.showing_ad, |d| {
                        let label = match (&s.ads.backup_player_type, s.ads.stripping_segments) {
                            (Some(pt), _) => format!("Ad blocked (using {pt} stream)"),
                            (None, true) => "Ad blocked (skipping ad segments)".to_string(),
                            _ => "Blocking ad…".to_string(),
                        };
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .px_2()
                                .py_0p5()
                                .rounded(theme::radius_sm())
                                .bg(theme::accent_soft())
                                .text_xs()
                                .text_color(theme::text())
                                .child(icon("shield").size_3p5().text_color(theme::success()))
                                .child(label),
                        )
                    })
                    .when(!qualities.is_empty(), |d| {
                        let this = this.clone();
                        d.child(
                            Select::new("quality", qualities, current_q, move |q, _, cx| {
                                this.update(cx, |p, cx| p.set_quality(&q, cx));
                            })
                            .compact(),
                        )
                    })
                    .when_some(self.overlay_chat.filter(|_| !self.in_pip), |d, on| {
                        d.child(
                            widgets::icon_button_tinted("overlay-chat", "message", if on { theme::accent_ink() } else { theme::text() }, cx.listener(|_, _, _, cx| cx.emit(PlayerEvent::ToggleOverlayChat)))
                                .tooltip(move |_, cx| Tooltip::view(if on { "Hide chat overlay (C)" } else { "Show chat over the video (C)" }, cx)),
                        )
                    })
                    .when(!self.in_pip, |d| {
                        d.child(
                            widgets::icon_button("pip", "pip", cx.listener(|this, _, w, cx| this.toggle_pip(&TogglePip, w, cx)))
                                .tooltip(|_, cx| Tooltip::view("Picture in picture (P)", cx)),
                        )
                        .child(
                            widgets::icon_button("theater", "theater", cx.listener(|this, _, w, cx| this.toggle_theater(&ToggleTheater, w, cx)))
                                .tooltip(|_, cx| Tooltip::view("Theater mode (T)", cx)),
                        )
                        .child(
                            widgets::icon_button("fullscreen", is_fullscreen_icon, cx.listener(|this, _, w, cx| this.toggle_fullscreen(&ToggleFullscreen, w, cx)))
                                .tooltip(|_, cx| Tooltip::view("Fullscreen (F / double-click)", cx)),
                        )
                    }),
            )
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
            PlaybackState::Ended => Some(if s.is_live { "Stream ended".into() } else { "Ended — press play to watch again".into() }),
            PlaybackState::Idle if self.info.is_none() => Some("Nothing playing".into()),
            _ => None,
        };

        let audio_only = s.quality.as_deref().is_some_and(|q| q.to_lowercase().contains("audio"));
        if audio_only {
            self.frame = None;
        }
        let video = VideoSurface {
            bars: theme::bg(),
            frame: self.frame.as_ref().filter(|_| !audio_only).map(|f| {
                let image = match &f.image {
                    FrameImage::Atlas { image, buffer } => FrameImage::Atlas { image: image.clone(), buffer: *buffer },
                    #[cfg(target_os = "macos")]
                    FrameImage::Surface(pb) => FrameImage::Surface(pb.clone()),
                    #[cfg(target_os = "windows")]
                    FrameImage::D3d11(texture) => FrameImage::D3d11(texture.clone()),
                    #[cfg(target_os = "linux")]
                    FrameImage::Dmabuf(dmabuf) => FrameImage::Dmabuf(dmabuf.clone()),
                };
                (image, f.visible)
            }),
        };

        let docked = self.console && !self.console_overlay;
        let floating = self.console && self.console_overlay;
        if self.screen_hovered && !show_controls && !docked && window.is_window_active() {
            if !self.cursor_hidden {
                self.cursor_hidden = true;
                cx.hide_cursor_until_mouse_moves();
            }
        } else {
            self.cursor_hidden = false;
        }
        let screen = theme::on_video(|| div()
            .id("screen")
            .relative()
            .flex_1()
            .min_h_0()
            .bg(gpui::black())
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
            .when(audio_only && s.state != PlaybackState::Error, |d| {
                let name = self.info.as_ref().map(|i| i.channel_name.clone()).unwrap_or_default();
                let best = s.qualities.iter().find(|q| !q.to_lowercase().contains("audio")).cloned();
                let player = self.player.clone();
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_4()
                        .bg(theme::well())
                        .child(
                            div()
                                .size(px(72.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(theme::radius_sm())
                                .bg(theme::marker())
                                .border(px(theme::border_w()))
                                .border_color(theme::border())
                                .child(icon("volume").size(px(34.)).text_color(theme::on_marker())),
                        )
                        .child(widgets::display_name(&name, 22.).text_color(theme::text()))
                        .child(widgets::lcd("AUDIO ONLY"))
                        .when_some(best, |d, q| {
                            d.child(widgets::button("to-video", "Show video", widgets::ButtonStyle::Secondary, move |_, _, _| {
                                player.set_quality(&q);
                            }))
                        }),
                )
            })
            .when_some(overlay_text, |d, text| {
                let is_error = s.state == PlaybackState::Error;
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .child(
                            div()
                                .relative()
                                .px_6()
                                .py_3()
                                .rounded(theme::radius_sm())
                                .bg(theme::overlay())
                                .border_1()
                                .border_color(if is_error { theme::danger() } else { theme::accent().alpha(0.6) })
                                .font_family(theme::mono_font())
                                .text_size(px(16.))
                                .text_color(if is_error { theme::danger() } else { gpui::white() })
                                .max_w(px(520.))
                                .flex()
                                .gap_2()
                                .child(div().text_color(if is_error { theme::danger() } else { theme::accent() }).child("›"))
                                .child(text.to_lowercase()),
                        )
                        .when(is_error, |d| {
                            d.child(widgets::button("retry", "Retry", widgets::ButtonStyle::Primary, cx.listener(|this, _, _, cx| {
                                this.player.resume();
                                this.poke(cx);
                            })))
                        }),
                )
            })
            .when(show_stats, |d| {
                let lines = vec![
                    format!("State: {:?}", s.state),
                    format!("Quality: {}", s.quality.clone().unwrap_or_default()),
                    format!("Resolution: {}", s.video_size.map(|(w, h)| format!("{w}x{h}")).unwrap_or("-".into())),
                    format!("Buffer: {:.1}s", s.buffered),
                    format!("Latency: {}", s.latency.map(|l| format!("{l:.1}s")).unwrap_or("-".into())),
                    format!("Frames decoded/dropped: {}/{}", s.decoded_frames, s.dropped_frames),
                    format!("Decoder: {}", s.decoder.unwrap_or("-")),
                    format!("Ad block: {}", if s.ads.showing_ad { "blocking" } else { "idle" }),
                ];
                d.child(
                    div()
                        .absolute()
                        .top_2()
                        .left_2()
                        .p_2()
                        .rounded(theme::radius_sm())
                        .bg(theme::overlay())
                        .border_1()
                        .border_color(theme::accent().alpha(0.5))
                        .font_family(theme::mono_font())
                        .text_size(px(12.))
                        .text_color(theme::text())
                        .children(lines.into_iter().map(|l| div().child(l))),
                )
            })
            .when(show_controls && !docked && self.info.is_some(), |d| {
                let info = self.info.clone().unwrap();
                d.when(!floating, |d| d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .px_3()
                        .pt_2()
                        .pb_6()
                        .bg(gpui::linear_gradient(
                            180.,
                            gpui::linear_color_stop(gpui::rgba(0x000000aa), 0.),
                            gpui::linear_color_stop(gpui::rgba(0x00000000), 1.),
                        ))
                        .when(!show_stats && !self.compact, |d| {
                            let shown = if info.title.is_empty() { widgets::shorten_name(&info.channel_name).into_owned() } else { format!("{} — {}", widgets::shorten_name(&info.channel_name), info.title) };
                            let full = if info.title.is_empty() { info.channel_name.clone() } else { format!("{} — {}", info.channel_name, info.title) };
                            d.child(widgets::fit_text_as("player-title", shown, full).text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme::text()))
                        }),
                ))
                .child(
                    div()
                        .id("controls-overlay")
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            this.controls_hovered = *hovered;
                            cx.notify();
                        }))
                        .when(!floating, |d| d.child(self.render_controls(cx)))
                        .when(floating, |d| {
                            d.pt_8().bg(gpui::linear_gradient(
                                0.,
                                gpui::linear_color_stop(gpui::rgba(0x000000d9), 0.),
                                gpui::linear_color_stop(gpui::rgba(0x00000000), 1.),
                            ))
                            .child(
                                gpui::AnyView::from(self.console_view.clone())
                                    .cached(gpui::StyleRefinement::default().w_full().h(px(console_height())).flex_none()),
                            )
                        }),
                )
            }));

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
            .bg(gpui::black())
            .child(theme::video_layer(screen))
            .when(docked && self.info.is_some(), |d| {
                d.child(
                    gpui::AnyView::from(self.console_view.clone())
                        .cached(gpui::StyleRefinement::default().w_full().h(px(console_height())).flex_none()),
                )
            })
    }
}

pub struct ConsoleView {
    pv: WeakEntity<PlayerView>,
    player: Arc<Player>,
    app_state: Entity<AppState>,
    bookmarking: Option<(Entity<crate::widgets::input::TextInput>, f64, gpui::Subscription)>,
}

impl ConsoleView {
    fn new(pv: WeakEntity<PlayerView>, player: Arc<Player>, cx: &mut Context<Self>) -> Self {
        Self { pv, player, app_state: AppState::global(cx), bookmarking: None }
    }

    fn vod_info(&self, cx: &App) -> Option<WatchInfo> {
        self.pv.upgrade()?.read(cx).info().filter(|i| i.kind == HistoryKind::Vod).cloned()
    }

    fn toggle_bookmark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::widgets::input::{InputEvent, TextInput};
        if self.bookmarking.take().is_some() || crate::clicks::just_dismissed("bookmark") {
            cx.notify();
            return;
        }
        let time = self.player.status().position;
        let input = cx.new(|cx| {
            let mut i = TextInput::new("Note (optional)", cx);
            i.max_len = Some(300);
            i
        });
        let sub = cx.subscribe_in(&input, window, |this: &mut ConsoleView, _, ev: &InputEvent, _, cx| match ev {
            InputEvent::Submit => this.save_bookmark(cx),
            InputEvent::Escape => {
                this.bookmarking = None;
                cx.notify();
            }
            _ => {}
        });
        let fh = input.focus_handle(cx);
        window.focus(&fh, cx);
        self.bookmarking = Some((input, time, sub));
        cx.notify();
    }

    fn save_bookmark(&mut self, cx: &mut Context<Self>) {
        let Some((input, time, _)) = self.bookmarking.take() else { return };
        let Some(info) = self.vod_info(cx) else { return };
        let now = chrono::Utc::now();
        let b = crate::userdata::VodBookmark {
            id: now.timestamp_millis(),
            vod_id: info.id.clone(),
            channel_login: info.channel_login.clone(),
            channel_name: info.channel_name.clone(),
            title: info.title.clone(),
            thumbnail: info.thumbnail.clone(),
            time,
            note: input.read(cx).text().trim().to_string(),
            created_at: now.timestamp(),
        };
        self.app_state.update(cx, |s, cx| s.add_vod_bookmark(b, cx));
        cx.notify();
    }

    fn render_bookmark_popover(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (input, time, _) = self.bookmarking.as_ref()?;
        let input = input.clone();
        let time = *time;
        Some(
            gpui::deferred(
                gpui::anchored().anchor(gpui::Anchor::BottomRight).snap_to_window_with_margin(px(8.)).child(
                    div()
                        .id("bookmark-popover")
                        .occlude()
                        .mb_2()
                        .w(px(300.))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_3()
                        .rounded(theme::radius_sm())
                        .bg(theme::surface_2())
                        .border(px(theme::border_w()))
                        .border_color(theme::border())
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            crate::clicks::dismissed("bookmark");
                            this.bookmarking = None;
                            cx.notify();
                        }))
                        .child(widgets::section_title(format!("Bookmark at {}", widgets::format_duration(time))))
                        .child(crate::widgets::input::text_field(&input, window, cx).h(px(30.)).px_3())
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .items_center()
                                .child(div().text_xs().text_color(theme::text_dim()).child("Saved in History → Bookmarks"))
                                .child(widgets::button("save-bookmark", "Save", widgets::ButtonStyle::Primary, cx.listener(|this, _, _, cx| this.save_bookmark(cx)))),
                        ),
                ),
            )
            .with_priority(4)
            .into_any_element(),
        )
    }

    fn with_pv(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut PlayerView, &mut Window, &mut Context<PlayerView>),
    ) {
        self.pv.update(cx, |pv, cx| f(pv, window, cx)).ok();
        cx.notify();
    }
}

impl Render for ConsoleView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let floating = self.pv.upgrade().is_some_and(|pv| pv.read(cx).console_overlay);
        if floating {
            theme::video_layer(theme::on_video(|| self.render_console(true, window, cx))).into_any_element()
        } else {
            self.render_console(false, window, cx).into_any_element()
        }
    }
}

const CONSOLE_ONE_ROW_W: f32 = 640.;

fn console_narrow() -> bool {
    !crate::pages::cards::page_at_least(CONSOLE_ONE_ROW_W)
}

fn console_height() -> f32 {
    if console_narrow() { 92. } else { 56. }
}

impl ConsoleView {
    fn render_console(&mut self, floating: bool, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let s = self.player.status();
        let playing = matches!(s.state, PlaybackState::Playing | PlaybackState::Buffering | PlaybackState::Loading);
        let pv = self.pv.clone();
        let qualities = quality_options(&s.qualities);
        let current_q = s.quality.clone().unwrap_or_default();
        let dur = s.duration.unwrap_or(0.0).max(1.0);
        let player = self.player.clone();
        let vod = self.vod_info(cx);
        let (marks, watched_until) = match &vod {
            Some(info) => {
                let state = self.app_state.read(cx);
                let mut marks: Vec<(f32, gpui::Hsla)> = state
                    .history
                    .vod_bookmarks
                    .iter()
                    .filter(|b| b.vod_id == info.id)
                    .map(|b| (b.time as f32, theme::marker()))
                    .collect();
                let until = state.history.watched_until(&info.id);
                if let Some(u) = until {
                    marks.push((u as f32, theme::success()));
                }
                (marks, until)
            }
            None => (Vec::new(), None),
        };
        let popover = self.render_bookmark_popover(window, cx);
        let overlay_chat = self.pv.upgrade().and_then(|pv| pv.read(cx).overlay_chat);
        let mono = |t: String| {
            div()
                .flex_none()
                .font_family(theme::mono_font())
                .font_weight(gpui::FontWeight::BOLD)
                .text_size(px(12.))
                .text_color(theme::text())
                .child(t)
        };

        let middle = if s.is_live {
            let behind = s.latency.unwrap_or(0.0);
            div()
                .flex()
                .flex_1()
                .items_center()
                .gap_3()
                .child(widgets::live_badge())
                .child(mono(match s.state {
                    PlaybackState::Loading => "Connecting…".into(),
                    PlaybackState::Buffering => "Buffering…".into(),
                    PlaybackState::Paused => "Paused".into(),
                    _ if s.latency.is_some() => format!("{behind:.1}s behind"),
                    _ => String::new(),
                }))
                .when(s.ads.showing_ad, |d| d.child(widgets::pill("Ad blocked", theme::marker(), theme::on_marker())))
                .child(div().flex_1())
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_1()
                .items_center()
                .gap_3()
                .child(mono(widgets::format_duration(s.position)).min_w(px(62.)).flex().justify_end())
                .child(div().flex_1().child(
                    Slider::new("seek", s.position as f32, 0.0, dur as f32, move |v, _, _| player.seek(v as f64))
                        .scrub(|v| widgets::format_duration(v as f64))
                        .marks(marks),
                ))
                .child(mono(s.duration.map(widgets::format_duration).unwrap_or_else(|| "--:--".into())))
                .when_some(vod.clone(), |d, info| {
                    let position = s.position;
                    let marked = watched_until.map(widgets::format_duration);
                    d.child(
                        div()
                            .relative()
                            .child(
                                widgets::icon_button("bookmark-moment", "star", cx.listener(|this, _, window, cx| this.toggle_bookmark(window, cx)))
                                    .tooltip(|_, cx| Tooltip::view("Bookmark this moment (with a note)", cx)),
                            )
                            .children(popover),
                    )
                    .child(
                        widgets::icon_button_tinted("mark-watched", "check", if watched_until.is_some() { theme::readable_on(theme::success(), theme::surface(), 3.) } else { theme::text() }, cx.listener(move |this, _, _, cx| {
                            let id = info.id.clone();
                            this.app_state.update(cx, |s, cx| s.set_watched_until(&id, Some(position), cx));
                        }))
                        .when_some(watched_until, |b, until| {
                            let player = self.player.clone();
                            b.on_mouse_down(MouseButton::Right, move |_, _, cx| {
                                cx.stop_propagation();
                                player.seek(until);
                            })
                        })
                        .tooltip(move |_, cx| {
                            Tooltip::view(
                                match &marked {
                                    Some(m) => format!("Click: mark \"watched up to here\" · Right-click: jump back to {m}"),
                                    None => "Mark \"watched up to here\"".to_string(),
                                },
                                cx,
                            )
                        }),
                    )
                })
                .into_any_element()
        };

        let narrow = console_narrow();
        let gap = px(if narrow { 6. } else { 12. });
        let head = div().flex().items_center().gap(gap).when(narrow, |d| d.w_full()).when(!narrow, |d| d.flex_1())
            .child(
                widgets::orb_button("console-play", if playing { "pause" } else { "play" }, 36., cx.listener(|this, _, w, cx| this.with_pv(w, cx, |pv, w, cx| pv.toggle_pause(&TogglePause, w, cx))))
                    .tooltip(|_, cx| Tooltip::view("Play / Pause (Space)", cx)),
            )
            .child(middle);
        let tail = div()
            .flex()
            .items_center()
            .gap(gap)
            .when(narrow, |d| d.w_full().justify_end())
            .child(
                widgets::icon_button("mute", if s.muted || s.volume == 0.0 { "volume-x" } else { "volume" }, cx.listener(|this, _, w, cx| this.with_pv(w, cx, |pv, w, cx| pv.toggle_mute(&ToggleMute, w, cx))))
                    .tooltip(|_, cx| Tooltip::view("Mute (M)", cx)),
            )
            .child(
                Slider::new("volume", if s.muted { 0.0 } else { s.volume }, 0.0, 1.0, {
                    let pv = pv.clone();
                    let me = cx.entity();
                    move |v, _, cx| {
                        pv.update(cx, |p, cx| p.set_volume(v, cx)).ok();
                        me.update(cx, |_, cx| cx.notify());
                    }
                })
                .width(px(if narrow { 56. } else { 96. })),
            )
            .when(!s.is_live && s.duration.is_some(), |d| {
                let player = self.player.clone();
                let speeds: Vec<(SharedString, SharedString)> = ["0.5", "0.75", "1", "1.25", "1.5", "1.75", "2", "3"]
                    .iter()
                    .map(|v| (SharedString::from(*v), SharedString::from(format!("{v}×"))))
                    .collect();
                let current = format!("{}", (self.player.speed() * 100.0).round() / 100.0);
                d.child(
                    Select::new("speed", speeds, current, move |v, _, _| {
                        player.set_speed(v.parse().unwrap_or(1.0));
                    })
                    .compact(),
                )
            })
            .when(!qualities.is_empty(), |d| {
                let pv = pv.clone();
                d.child(
                    Select::new("quality", qualities, current_q, move |q, _, cx| {
                        pv.update(cx, |p, cx| p.set_quality(&q, cx)).ok();
                    })
                    .compact(),
                )
            })
            .when_some(overlay_chat, |d, on| {
                d.child(
                    widgets::icon_button_tinted("overlay-chat", "message", if on { theme::accent_ink() } else { theme::text() }, cx.listener(|this, _, _, cx| {
                        this.pv.update(cx, |_, cx| cx.emit(PlayerEvent::ToggleOverlayChat)).ok();
                    }))
                    .tooltip(move |_, cx| Tooltip::view(if on { "Hide chat overlay (C)" } else { "Show chat over the video (C)" }, cx)),
                )
            })
            .child(
                widgets::icon_button("pip", "pip", cx.listener(|this, _, w, cx| this.with_pv(w, cx, |pv, w, cx| pv.toggle_pip(&TogglePip, w, cx))))
                    .tooltip(|_, cx| Tooltip::view("Picture in picture (P)", cx)),
            )
            .child(
                widgets::icon_button("theater", "theater", cx.listener(|this, _, w, cx| this.with_pv(w, cx, |pv, w, cx| pv.toggle_theater(&ToggleTheater, w, cx))))
                    .tooltip(|_, cx| Tooltip::view("Theater mode (T)", cx)),
            )
            .child(
                widgets::icon_button("fullscreen", "maximize", cx.listener(|this, _, w, cx| this.with_pv(w, cx, |pv, w, cx| pv.toggle_fullscreen(&ToggleFullscreen, w, cx))))
                    .tooltip(|_, cx| Tooltip::view("Fullscreen (F / double-click video)", cx)),
            );
        div()
            .size_full()
            .flex()
            .gap(gap)
            .when(narrow, |d| d.flex_col().justify_center().gap_1().px_3())
            .when(!narrow, |d| d.items_center().px_4())
            .when(!floating, |d| d.bg(theme::surface()).border_t(px(theme::border_w())).border_color(theme::border()))
            .child(head)
            .child(tail)
    }
}

fn quality_options(names: &[String]) -> Vec<(SharedString, SharedString)> {
    names.iter().map(|q| (SharedString::from(q.clone()), SharedString::from(q.replace('_', " ")))).collect()
}

impl Drop for PlayerView {
    fn drop(&mut self) {
        self.player.stop();
    }
}

struct VideoSurface {
    frame: Option<(FrameImage, (u32, u32))>,
    bars: gpui::Hsla,
}

impl Element for VideoSurface {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        let Some((image, (vw, vh))) = self.frame.take() else { return };
        if vw == 0 || vh == 0 {
            return;
        }
        let aspect = vw as f32 / vh as f32;
        let (bwid, bhei) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let (w, h) = if bwid / bhei > aspect { (bhei * aspect, bhei) } else { (bwid, bwid / aspect) };
        let origin = point(
            bounds.origin.x + px((bwid - w) / 2.0),
            bounds.origin.y + px((bhei - h) / 2.0),
        );
        let visible = Bounds::new(origin, size(px(w), px(h)));
        window.paint_quad(gpui::fill(bounds, self.bars));
        match image {
            FrameImage::Atlas { image, buffer: (bw, bh) } => {
                let full = Bounds::new(origin, size(px(w * bw as f32 / vw as f32), px(h * bh as f32 / vh as f32)));
                window.paint_image(visible, full, Corners::default(), image, 0, false).ok();
            }
            #[cfg(target_os = "macos")]
            FrameImage::Surface(pb) => window.paint_surface(visible, pb),
            #[cfg(target_os = "windows")]
            FrameImage::D3d11(texture) => window.paint_surface(visible, texture),
            #[cfg(target_os = "linux")]
            FrameImage::Dmabuf(dmabuf) => window.paint_surface(visible, dmabuf),
        }
    }
}
