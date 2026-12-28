use gpui::{
    Anchor, Animation, AnimationExt, AnyElement, App, AppContext, Context, Div, ElementId,
    Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, anchored, deferred, div,
    prelude::*, px,
};
use player::{PlaybackState, Status};

use super::{
    CONTROLS_FADE_IN, CONTROLS_FADE_OUT, ControlsFade, OverlayMenu, PlayerEvent, PlayerView,
    ToggleFullscreen, ToggleMute, TogglePause, TogglePip, ToggleTheater, WatchInfo,
};
use crate::components;
use crate::theme;
use crate::userdata::HistoryKind;
use crate::widgets::input::{InputEvent, TextInput, text_field};
use crate::widgets::{self, Slider, Tooltip, icon};

impl PlayerView {
    pub(super) fn render_controls(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.status.clone();
        let playing = matches!(s.state, PlaybackState::Playing | PlaybackState::Buffering | PlaybackState::Loading);
        let position_text = (!s.is_live).then(|| components::vod_time_range(s.position, s.duration));

        let seek_bar = (!s.is_live).then(|| {
            let dur = s.duration.unwrap_or(0.0).max(1.0);
            let player = self.player.clone();
            div().px_3().child(
                Slider::new("seek", s.position as f32, 0.0, dur as f32, move |v, _, _| {
                    player.seek(v as f64);
                })
                .spans(components::vod_muted_spans(&s.muted_segments))
                .scrub(components::vod_scrub_label(s.muted_segments.clone())),
            )
        });

        let current_q = s.quality.clone().unwrap_or_default();
        let this = cx.entity();

        div()
            .pt_8()
            .pb_1()
            .bg(theme::hud_gradient_bottom())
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
                        widgets::icon_button(
                            "play",
                            if playing { "pause" } else { "play" },
                            cx.listener(|this, _, w, cx| this.toggle_pause(&TogglePause, w, cx)),
                        )
                        .tooltip(|_, cx| Tooltip::view("Play/Pause (Space)", cx)),
                    )
                    .child(components::volume_control(
                        s.muted,
                        s.volume,
                        px(90.),
                        px(4.),
                        cx.listener(|this, _, w, cx| this.toggle_mute(&ToggleMute, w, cx)),
                        {
                            let this = this.clone();
                            move |v, _, cx| this.update(cx, |p, cx| p.set_volume(v, cx))
                        },
                    ))
                    .when(s.is_live, |d| d.child(components::live_status(&s, true)))
                    .when_some(position_text, |d, t| d.child(div().ml_2().text_xs().text_color(theme::text()).child(t)))
                    .child(div().flex_1())
                    .children(components::vod_muted_badge(&s, true))
                    .children(components::ad_blocked_badge(&s.ads, true))
                    .children(components::quality_select(&s.qualities, current_q, move |q, _, cx| {
                        this.update(cx, |p, cx| p.set_quality(&q, cx));
                    }))
                    .when(!self.in_pip, |d| {
                        d.child(components::mode_buttons(
                            self.overlay_chat,
                            px(4.),
                            cx.listener(|_, _, _, cx| cx.emit(PlayerEvent::ToggleOverlayChat)),
                            cx.listener(|this, _, w, cx| this.toggle_pip(&TogglePip, w, cx)),
                            cx.listener(|this, _, w, cx| this.toggle_theater(&ToggleTheater, w, cx)),
                            cx.listener(|this, _, w, cx| this.toggle_fullscreen(&ToggleFullscreen, w, cx)),
                        ))
                    }),
            )
    }

    pub(super) fn render_audio_only(&self, s: &Status) -> AnyElement {
        let name = self.info.as_ref().map(|i| i.channel_name.clone()).unwrap_or_default();
        let best = s.qualities.iter().find(|q| !q.to_lowercase().contains("audio")).cloned();
        let player = self.player.clone();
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
                    .border(theme::border_px())
                    .border_color(theme::border())
                    .child(icon("volume").size(px(34.)).text_color(theme::on_marker())),
            )
            .child(widgets::display_name(&name, 22.).text_color(theme::text()))
            .child(widgets::lcd("AUDIO ONLY"))
            .when_some(best, |d, q| {
                d.child(widgets::button("to-video", "Show video", widgets::ButtonStyle::Secondary, move |_, _, _| {
                    player.set_quality(&q);
                }))
            })
            .into_any_element()
    }

    pub(super) fn render_status_overlay(&self, text: String, is_error: bool, cx: &mut Context<Self>) -> AnyElement {
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(
                widgets::mono(16.)
                    .relative()
                    .px_6()
                    .py_3()
                    .rounded(theme::radius_sm())
                    .bg(theme::overlay())
                    .border(theme::border_px())
                    .border_color(if is_error { theme::danger() } else { theme::accent().alpha(0.6) })
                    .text_color(if is_error { theme::danger() } else { theme::on_media() })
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
            })
            .into_any_element()
    }

    pub(super) fn render_stats_overlay(&self, s: &Status) -> AnyElement {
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
        widgets::mono(12.)
            .absolute()
            .top_2()
            .left_2()
            .p_2()
            .rounded(theme::radius_sm())
            .bg(theme::overlay())
            .border(theme::border_px())
            .border_color(theme::accent().alpha(0.5))
            .text_color(theme::text())
            .children(lines.into_iter().map(|l| div().child(l)))
            .into_any_element()
    }

    pub(super) fn render_title_bar(&self, show_stats: bool) -> AnyElement {
        let info = self.info.clone().unwrap();
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .px_3()
            .pt_2()
            .pb_6()
            .bg(theme::hud_gradient_top())
            .when(!show_stats && !self.compact, |d| {
                let shown = if info.title.is_empty() {
                    widgets::shorten_name(&info.channel_name).into_owned()
                } else {
                    format!("{} — {}", widgets::shorten_name(&info.channel_name), info.title)
                };
                let full = if info.title.is_empty() {
                    info.channel_name.clone()
                } else {
                    format!("{} — {}", info.channel_name, info.title)
                };
                d.child(widgets::fit_text_as("player-title", shown, full).text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme::text()))
            })
            .into_any_element()
    }

    pub(super) fn render_muted_warning(&self, s: &Status, top_inset: bool, cx: &mut Context<Self>) -> AnyElement {
        let in_muted = s.is_in_muted_segment();
        let message = if in_muted {
            "Audio for this portion of the video is muted due to copyrighted content."
        } else {
            "Audio for portions of this video has been muted due to copyrighted content (marked in red on the timeline)."
        };
        div()
            .absolute()
            .top(px(if top_inset { 48. } else { 12. }))
            .left_3()
            .right_3()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("vod-muted-banner")
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .min_w_0()
                    .max_w(px(620.))
                    .overflow_hidden()
                    .px_3()
                    .py_1p5()
                    .rounded(theme::radius_sm())
                    .bg(theme::overlay())
                    .border(theme::border_px())
                    .border_color(if in_muted { theme::danger() } else { theme::danger().opacity(0.65) })
                    .text_xs()
                    .line_height(px(16.))
                    .text_color(theme::on_media())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(icon("volume-x").size_3p5().flex_none().text_color(theme::danger()))
                    .child(div().flex_initial().min_w_0().overflow_hidden().child(message))
                    .child(
                        widgets::icon_button_sm_tinted(
                            "dismiss-muted-warning",
                            "x",
                            theme::on_media(),
                            cx.listener(|this, _, _, cx| {
                                this.mute_warning_dismissed = true;
                                cx.notify();
                            }),
                        )
                        .tooltip(|_, cx| Tooltip::view("Dismiss", cx)),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_controls_overlay(&mut self, cx: &mut Context<Self>) -> AnyElement {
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
            .child(self.render_controls(cx))
            .into_any_element()
    }

    pub(super) fn render_watch_overlay(&mut self, fade: ControlsFade, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let show_stats = self.app_state.read(cx).settings.player.show_stats;
        let title = (self.title_overlay && self.controls_wanted()).then(|| self.render_title_bar(show_stats));
        let controls = self.render_watch_controls(window, cx);
        let stack = div().absolute().inset_0().children(title).child(controls);
        match fade {
            ControlsFade::In { serial, animate } => {
                if animate {
                    stack
                        .with_animation(
                            ElementId::Name(format!("watch-controls-in-{serial}").into()),
                            Animation::new(CONTROLS_FADE_IN).with_easing(|t| 1. - (1. - t).powi(2)),
                            |el, t| el.opacity(t),
                        )
                        .into_any_element()
                } else {
                    stack.into_any_element()
                }
            }
            ControlsFade::Out { serial } => stack
                .with_animation(
                    ElementId::Name(format!("watch-controls-out-{serial}").into()),
                    Animation::new(CONTROLS_FADE_OUT),
                    |el, t| el.opacity(1. - t),
                )
                .into_any_element(),
        }
    }

    fn render_watch_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let s = self.status.clone();
        let narrow = self.compact || !crate::pages::cards::page_at_least(theme::breakpoint::MEDIUM);
        let playing = matches!(s.state, PlaybackState::Playing | PlaybackState::Buffering | PlaybackState::Loading);
        let vod = self.info.as_ref().filter(|i| i.kind == HistoryKind::Vod).cloned();
        let watched_until = vod.as_ref().and_then(|info| self.app_state.read(cx).history.watched_until(&info.id));
        let mut bar = div()
            .id("watch-controls-overlay")
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .flex()
            .flex_col()
            .bg(theme::hud_gradient_bottom())
            .when(narrow, |d| d.pt_8().pb_1p5().px_2())
            .when(!narrow, |d| d.pt_10().pb_2().px_3())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.controls_hovered = *hovered;
                this.last_activity = std::time::Instant::now();
                cx.notify();
            }));

        if !s.is_live {
            bar = bar.child(self.render_seek_row(&s, vod.as_ref(), watched_until, narrow, cx));
        }

        let play = self.render_play_button(playing, cx);
        let volume_width = px(if narrow { 56. } else { 88. });
        let speed = (!s.is_live && s.duration.is_some()).then(|| self.render_speed_menu(cx));
        let bookmark = vod.as_ref().map(|_| self.render_bookmark_button(window, cx));
        let watched = vod
            .as_ref()
            .map(|info| self.render_watched_button(info, watched_until, cx));

        if narrow {
            let mut right = div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap_x_2()
                .gap_y_1()
                .child(self.render_volume(&s, volume_width, cx))
                .children(speed)
                .children(bookmark)
                .children(watched)
                .children((!s.is_live).then(|| components::vod_muted_badge(&s, false)).flatten())
                .children(components::ad_blocked_badge(&s.ads, false))
                .child(self.render_quality_menu(&s, cx));
            if !self.in_pip {
                right = right.child(self.render_mode_buttons(cx));
            }
            let mut head = div().flex().flex_wrap().items_center().gap_x_2().gap_y_1().min_w_0().px(px(2.)).child(play);
            if s.is_live {
                head = head.child(self.render_live_status(&s));
            } else {
                head = head.child(self.render_vod_time(&s));
            }
            bar = bar.child(div().flex().flex_col().gap_2().child(head).child(right));
        } else {
            let mut row = div()
                .flex()
                .items_center()
                .gap_2()
                .px(px(2.))
                .child(play)
                .child(self.render_volume(&s, volume_width, cx));
            if s.is_live {
                row = row.child(self.render_live_status(&s));
            } else {
                row = row.child(self.render_vod_time(&s));
            }
            row = row.child(div().flex_1());
            if !s.is_live {
                row = row.children(components::vod_muted_badge(&s, true));
            }
            row = row
                .children(components::ad_blocked_badge(&s.ads, false))
                .children(speed)
                .children(bookmark)
                .children(watched)
                .child(self.render_quality_menu(&s, cx));
            if !self.in_pip {
                row = row.child(self.render_mode_buttons(cx));
            }
            bar = bar.child(row);
        }
        bar.into_any_element()
    }

    fn render_seek_row(&self, s: &Status, vod: Option<&WatchInfo>, watched_until: Option<f64>, narrow: bool, cx: &App) -> Div {
        let dur = s.duration.unwrap_or(0.0).max(1.0);
        let player = self.player.clone();
        let mut marks: Vec<(f32, Hsla)> = Vec::new();
        if let Some(info) = vod {
            let state = self.app_state.read(cx);
            for b in state.history.vod_bookmarks.iter().filter(|b| b.vod_id == info.id) {
                marks.push((b.time as f32, theme::marker()));
            }
        }
        if let Some(u) = watched_until {
            marks.push((u as f32, theme::success()));
        }
        div().px(px(if narrow { 2. } else { 8. })).pb_1().child(
            Slider::new("seek", s.position as f32, 0.0, dur as f32, move |v, _, _| player.seek(v as f64))
                .spans(components::vod_muted_spans(&s.muted_segments))
                .marks(marks)
                .scrub(components::vod_scrub_label(s.muted_segments.clone())),
        )
    }

    fn render_play_button(&mut self, playing: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("watch-play")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(36.))
            .rounded(theme::radius_sm())
            .bg(theme::accent())
            .cursor_pointer()
            .hover(|s| s.bg(theme::accent_hover()))
            .child(icon(if playing { "pause" } else { "play" }).size(px(18.)).text_color(theme::on_accent()))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, w, cx| this.toggle_pause(&TogglePause, w, cx)))
            .tooltip(|_, cx| Tooltip::view("Play/Pause (Space)", cx))
    }

    fn overlay_icon_button(
        &self,
        id: impl Into<ElementId>,
        icon_name: &str,
        on: bool,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let hover_bg = if on { theme::accent_hover() } else { theme::hover() };
        let tint = if on { theme::on_accent() } else { theme::text() };
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(32.))
            .rounded(theme::radius_sm())
            .when(on, |d| d.bg(theme::accent()))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .child(icon(icon_name).size(px(18.)).text_color(tint))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(on_click)
    }

    fn render_volume(&mut self, s: &Status, width: gpui::Pixels, cx: &mut Context<Self>) -> Div {
        let muted = s.muted || s.volume == 0.0;
        let this = cx.entity();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .child(
                self.overlay_icon_button(
                    "watch-mute",
                    if muted { "volume-x" } else { "volume" },
                    false,
                    cx.listener(|this, _, w, cx| this.toggle_mute(&ToggleMute, w, cx)),
                )
                .tooltip(move |_, cx| Tooltip::view(if muted { "Unmute (M)" } else { "Mute (M)" }, cx)),
            )
            .child(
                Slider::new("volume", if s.muted { 0.0 } else { s.volume }, 0.0, 1.0, move |v, _, cx| {
                    this.update(cx, |p, cx| p.set_volume(v, cx));
                })
                .width(width),
            )
    }

    fn render_live_status(&self, s: &Status) -> Div {
        let state_text = match s.state {
            PlaybackState::Loading => "Connecting…".to_string(),
            PlaybackState::Buffering => "Buffering…".to_string(),
            PlaybackState::Paused => "Paused".to_string(),
            _ if s.latency.is_some() => format!("{:.1}s behind", s.latency.unwrap_or_default()),
            _ => String::new(),
        };
        let uptime = self.started_at.as_deref().filter(|x| !x.is_empty()).map(widgets::uptime).filter(|u| !u.is_empty());
        let has_uptime = uptime.is_some();
        let live_ink = theme::readable_on(theme::live(), theme::bg(), 4.5);
        let mut row = div().flex().items_center().flex_wrap().gap_x_1p5().gap_y_0p5().min_w_0().child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .flex_none()
                .child(div().size(px(6.)).rounded_full().bg(theme::live()))
                .child(widgets::mono(11.).font_weight(FontWeight::BOLD).text_color(live_ink).child("live")),
        );
        if let Some(u) = uptime {
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .flex_none()
                    .child(div().size(px(3.)).rounded_full().bg(theme::text_dim()))
                    .child(widgets::mono(11.).text_color(theme::text_muted()).child(u)),
            );
        }
        if !state_text.is_empty() {
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .flex_none()
                    .when(has_uptime, |d| d.child(div().size(px(3.)).rounded_full().bg(theme::text_dim())))
                    .child(widgets::mono(11.).font_weight(FontWeight::BOLD).text_color(theme::text()).child(state_text)),
            );
        }
        row.children(components::ad_blocked_badge(&s.ads, false))
    }

    fn render_vod_time(&self, s: &Status) -> Div {
        widgets::mono(11.5).flex_none().text_color(theme::text()).child(components::vod_time_range(s.position, s.duration))
    }

    fn render_quality_menu(&mut self, s: &Status, cx: &mut Context<Self>) -> Div {
        let options = crate::components::player_controls::quality_options(&s.qualities);
        if options.is_empty() {
            return div();
        }
        let current = s.quality.clone().unwrap_or_default();
        let label = options
            .iter()
            .find(|(v, _)| v.as_ref() == current.as_str())
            .map(|(_, l)| l.to_string())
            .unwrap_or_else(|| current.clone());
        let open = self.menu == Some(OverlayMenu::Quality);
        let trigger = self.menu_trigger("watch-quality", &label, open, OverlayMenu::Quality, cx);
        let popup = open.then(|| self.menu_popup(OverlayMenu::Quality, options, current, cx));
        div().relative().flex_none().child(trigger).children(popup)
    }

    fn render_speed_menu(&mut self, cx: &mut Context<Self>) -> Div {
        let options: Vec<(SharedString, SharedString)> = ["0.5", "0.75", "1", "1.25", "1.5", "1.75", "2", "3"]
            .iter()
            .map(|v| (SharedString::from(*v), SharedString::from(format!("{v}×"))))
            .collect();
        let current = format!("{}", (self.player.speed() * 100.0).round() / 100.0);
        let label = options
            .iter()
            .find(|(v, _)| v.as_ref() == current.as_str())
            .map(|(_, l)| l.to_string())
            .unwrap_or_else(|| format!("{current}×"));
        let open = self.menu == Some(OverlayMenu::Speed);
        let trigger = self.menu_trigger("watch-speed", &label, open, OverlayMenu::Speed, cx);
        let popup = open.then(|| self.menu_popup(OverlayMenu::Speed, options, current, cx));
        div().relative().flex_none().child(trigger).children(popup)
    }

    fn menu_trigger(&mut self, id: &'static str, label: &str, open: bool, menu: OverlayMenu, cx: &mut Context<Self>) -> Stateful<Div> {
        let hover_bg = if open { theme::accent_hover() } else { theme::hover() };
        let ink = if open { theme::on_accent() } else { theme::text() };
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .h(px(32.))
            .px_2()
            .rounded(theme::radius_sm())
            .when(open, |d| d.bg(theme::accent()))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .text_color(ink)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                if crate::clicks::just_dismissed("watch-menu") {
                    return;
                }
                this.menu = if this.menu == Some(menu) { None } else { Some(menu) };
                this.last_activity = std::time::Instant::now();
                cx.notify();
            }))
            .child(widgets::mono(11.).flex_none().font_weight(FontWeight::BOLD).child(label.to_lowercase()))
            .child(icon(if open { "chevron-down" } else { "chevron-up" }).size(px(12.)).text_color(ink))
    }

    fn menu_popup(&mut self, menu: OverlayMenu, options: Vec<(SharedString, SharedString)>, selected: String, cx: &mut Context<Self>) -> AnyElement {
        let key = match menu {
            OverlayMenu::Quality => "q",
            OverlayMenu::Speed => "s",
        };
        let content = widgets::popover_surface("watch-menu-surface")
            .min_w(px(120.))
            .max_h(px(320.))
            .overflow_y_scroll()
            .p(px(theme::spacing::POPOVER_MENU_PAD))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                crate::clicks::dismissed("watch-menu");
                if this.menu.take().is_some() {
                    cx.notify();
                }
            }))
            .children(options.into_iter().enumerate().map(|(i, (value, label))| {
                let is_sel = value.as_ref() == selected.as_str();
                div()
                    .id(ElementId::Name(format!("watch-menu-{key}-{i}").into()))
                    .px_2()
                    .py_1()
                    .rounded(theme::radius_sm())
                    .font_family(theme::mono_font())
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(11.))
                    .whitespace_nowrap()
                    .text_color(if is_sel { theme::on_accent() } else { theme::text() })
                    .when(is_sel, |d| d.bg(theme::accent()))
                    .when(!is_sel, |d| d.hover(|s| s.bg(theme::hover())))
                    .cursor_pointer()
                    .child(label.to_lowercase())
                    .on_click(cx.listener(move |this, _, _, cx| match menu {
                        OverlayMenu::Quality => this.set_quality(&value, cx),
                        OverlayMenu::Speed => this.set_speed(value.as_ref().parse().unwrap_or(1.0), cx),
                    }))
            }));
        let popup = deferred(
            anchored()
                .anchor(Anchor::BottomRight)
                .snap_to_window_with_margin(px(theme::spacing::POPOVER_MARGIN))
                .child(div().mb(px(theme::spacing::POPOVER_OFFSET)).child(content)),
        )
        .with_priority(theme::z::POPOVER);
        div().absolute().top_0().right_0().child(popup).into_any_element()
    }

    fn render_mode_buttons(&mut self, cx: &mut Context<Self>) -> Div {
        let mut row = div().flex().flex_none().items_center().gap_1();
        if let Some(on) = self.overlay_chat {
            row = row.child(
                self.overlay_icon_button("watch-overlay-chat", "message", on, cx.listener(|_, _, _, cx| cx.emit(PlayerEvent::ToggleOverlayChat)))
                    .tooltip(move |_, cx| Tooltip::view(if on { "Hide chat overlay (C)" } else { "Show chat over the video (C)" }, cx)),
            );
        }
        row.child(
            self.overlay_icon_button("watch-pip", "pip", false, cx.listener(|this, _, w, cx| this.toggle_pip(&TogglePip, w, cx)))
                .tooltip(|_, cx| Tooltip::view("Picture in picture (P)", cx)),
        )
        .child(
            self.overlay_icon_button("watch-theater", "theater", false, cx.listener(|this, _, w, cx| this.toggle_theater(&ToggleTheater, w, cx)))
                .tooltip(|_, cx| Tooltip::view("Theater mode (T)", cx)),
        )
        .child(
            self.overlay_icon_button("watch-fullscreen", "maximize", false, cx.listener(|this, _, w, cx| this.toggle_fullscreen(&ToggleFullscreen, w, cx)))
                .tooltip(|_, cx| Tooltip::view("Fullscreen (F / double-click)", cx)),
        )
    }

    fn vod_info(&self, _cx: &App) -> Option<WatchInfo> {
        self.info.as_ref().filter(|i| i.kind == HistoryKind::Vod).cloned()
    }

    fn toggle_bookmark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        let sub = cx.subscribe_in(&input, window, |this: &mut PlayerView, _, ev: &InputEvent, _, cx| match ev {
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
        self.last_activity = std::time::Instant::now();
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
        self.last_activity = std::time::Instant::now();
        cx.notify();
    }

    fn render_bookmark_popover(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (input, time, _) = self.bookmarking.as_ref()?;
        let input = input.clone();
        let time = *time;
        Some(
            widgets::Popover::new(
                "bookmark-popover",
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(widgets::section_title(format!("Bookmark at {}", widgets::format_duration(time))))
                    .child(text_field(&input, window, cx).h(px(theme::spacing::CONTROL_H)).px_3())
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .child(div().text_xs().text_color(theme::text_dim()).child("Saved in History → Bookmarks"))
                            .child(widgets::button(
                                "save-bookmark",
                                "Save",
                                widgets::ButtonStyle::Primary,
                                cx.listener(|this, _, _, cx| this.save_bookmark(cx)),
                            )),
                    ),
            )
            .anchor(Anchor::BottomRight)
            .priority(theme::z::MODAL)
            .width(px(300.))
            .offset_bottom(px(8.))
            .dismiss_key("bookmark")
            .on_dismiss(cx.listener(|this, _, _, cx| {
                this.bookmarking = None;
                cx.notify();
            }))
            .into_any_element(),
        )
    }

    fn render_bookmark_button(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let popover = self.render_bookmark_popover(window, cx);
        let open = self.bookmarking.is_some();
        div().relative().flex_none().child(
            self.overlay_icon_button("watch-bookmark", "star", open, cx.listener(|this, _, window, cx| this.toggle_bookmark(window, cx)))
                .tooltip(|_, cx| Tooltip::view("Bookmark this moment (with a note)", cx)),
        )
        .children(popover)
    }

    fn render_watched_button(&mut self, info: &WatchInfo, watched_until: Option<f64>, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = info.id.clone();
        let marked = watched_until.map(widgets::format_duration);
        let position = self.status.position;
        let mut button = self
            .overlay_icon_button(
                "watch-mark-watched",
                "check",
                watched_until.is_some(),
                cx.listener(move |this, _, _, cx| {
                    let id = id.clone();
                    this.app_state.update(cx, |s, cx| s.set_watched_until(&id, Some(position), cx));
                }),
            )
            .tooltip(move |_, cx| {
                Tooltip::view(
                    match &marked {
                        Some(m) => format!("Click: mark \"watched up to here\" · Right-click: jump back to {m}"),
                        None => "Mark \"watched up to here\"".to_string(),
                    },
                    cx,
                )
            });
        if let Some(until) = watched_until {
            let player = self.player.clone();
            button = button.on_mouse_down(MouseButton::Right, move |_, _, cx| {
                cx.stop_propagation();
                player.seek(until);
            });
        }
        button
    }
}
