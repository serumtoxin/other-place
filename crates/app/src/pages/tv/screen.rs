use std::time::Duration;

use gpui::{
    AnyElement, Bounds, Context, InteractiveElement, IntoElement, ParentElement, Pixels,
    SharedString, Styled, canvas, div, point, prelude::*, px, size,
};
use twitch::gql::StreamCard;

use super::{STATIC_MS, TvPage};
use crate::components;
use crate::theme;
use crate::widgets;

impl TvPage {
    pub(super) fn render_screen(
        &self,
        since: Duration,
        static_on: bool,
        osd: bool,
        lower_third: bool,
        current: &Option<StreamCard>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
                .border(theme::border_px())
                .border_color(if i == 0 { moss } else { ink })
                .opacity((1. - k) * 0.5 * (1. - lift))
        }));

        let readout = {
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
                    .border(theme::border_px())
                    .border_color(theme::border())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(6.)).rounded_full().bg(moss))
                            .child(widgets::mono(10.).text_color(theme::text_dim()).child("other.place — tuner")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .child(widgets::mono(13.).text_color(theme::accent_ink()).child("ch"))
                            .child(
                                widgets::display_text(if self.channel_no > 0 { format!("{:02}", self.channel_no) } else { "--".into() }, 64.)
                                    .text_color(ink),
                            ),
                    )
                    .child(
                        widgets::mono(12.)
                            .flex()
                            .text_color(theme::text_muted())
                            .child(div().text_color(theme::accent_ink()).child("› "))
                            .child(if who.is_empty() { "finding a room".to_string() } else { format!("dropping in on {who}") })
                            .child(div().text_color(if cursor { ink } else { gpui::transparent_black() }).child("_")),
                    ),
            )
        };

        div()
            .id("tv-screen")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(theme::video_bg())
            .when(self.pip.is_none(), |d| d.child(self.player.clone()))
            .when(self.pip.is_some(), |d| {
                d.child(components::pip_placeholder(
                    "tv-pip-back",
                    widgets::ButtonStyle::Primary,
                    cx.listener(|this, _, _, cx| this.exit_pip(cx)),
                ))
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
                        .border(theme::border_px())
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
            .when_some(self.error.clone().filter(|_| !self.loading), |d, e| d.child(screen_message("No signal", Some(e))))
            .into_any_element()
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
        .border(theme::border_px())
        .border_color(theme::border())
        .child(div().size(px(if big { 7. } else { 5. })).rounded_full().bg(theme::accent()))
        .child(widgets::mono(if big { 12. } else { 10. }).text_color(theme::text_dim()).child("ch"))
        .child(widgets::display_text(if no > 0 { format!("{no:02}") } else { "--".into() }, if big { 36. } else { 18. }).text_color(theme::text()))
}

fn screen_message(title: impl Into<SharedString>, detail: Option<String>) -> gpui::Div {
    let title: SharedString = title.into();
    div().absolute().inset_0().flex().items_center().justify_center().child(
        div()
            .flex()
            .max_w(px(440.))
            .bg(theme::bg())
            .border(theme::border_px())
            .border_color(theme::border())
            .child(div().w(px(2.)).flex_none().bg(theme::accent()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_4()
                    .py_3()
                    .child(widgets::mono(10.).text_color(theme::text_dim()).child("other.place — tuner"))
                    .child(
                        widgets::mono(14.)
                            .flex()
                            .gap_2()
                            .text_color(theme::text())
                            .child(div().text_color(theme::accent_ink()).child("›"))
                            .child(SharedString::from(title.to_lowercase())),
                    )
                    .when_some(detail, |d, t| d.child(widgets::mono(11.).text_color(theme::text_muted()).child(t))),
            ),
    )
}
