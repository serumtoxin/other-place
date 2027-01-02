use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use player::{PlaybackState, Status};

use super::console::console_height;
use super::{PlayerEvent, PlayerView, ToggleFullscreen, ToggleMute, TogglePause, TogglePip, ToggleTheater};
use crate::components;
use crate::theme;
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
                    .when(s.is_live, |d| d.child(components::live_status(&s, true, true)))
                    .when_some(position_text, |d, t| d.child(div().ml_2().text_xs().text_color(theme::text()).child(t)))
                    .child(div().flex_1())
                    .children(components::vod_muted_badge(&s, true))
                    .children(components::ad_blocked_badge(&s.ads, true, true))
                    .children(components::quality_select(&s.qualities, current_q, true, move |q, _, cx| {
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

    pub(super) fn render_audio_only(&self, s: &Status, cx: &mut Context<Self>) -> AnyElement {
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
            .bg(theme::bg())
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| this.grab_focus(window, cx)))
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
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| this.grab_focus(window, cx)))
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
                    .capture_any_mouse_down(cx.listener(|this, _, window, cx| this.grab_focus(window, cx)))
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

    pub(super) fn render_controls_overlay(&mut self, floating: bool, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("controls-overlay")
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| this.grab_focus(window, cx)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.controls_hovered = *hovered;
                cx.notify();
            }))
            .when(!floating, |d| d.child(self.render_controls(cx)))
            .when(floating, |d| {
                d.pt_8()
                    .bg(theme::hud_gradient_bottom())
                    .child(
                        gpui::AnyView::from(self.console_view.clone())
                            .cached(gpui::StyleRefinement::default().w_full().h(px(console_height())).flex_none()),
                    )
            })
            .into_any_element()
    }
}
