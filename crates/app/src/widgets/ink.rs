use std::time::{Duration, Instant};

use gpui::{
    IntoElement, ParentElement, Styled, Transformation, canvas, div, point,
    prelude::FluentBuilder, px, radians, svg,
};

use crate::theme;

thread_local! {
    static EPOCH: Instant = Instant::now();
}

fn phase(period: Duration) -> f32 {
    EPOCH.with(|e| (e.elapsed().as_secs_f32() / period.as_secs_f32()).fract())
}

fn next_loop_frame() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |_, _, window, _| {
            if window.is_window_active() {
                window.request_animation_frame();
            }
        },
    )
    .size_0()
}

fn keyframes(t: f32, frames: &[(f32, f32, f32)]) -> (f32, f32) {
    let ease = |x: f32| if x < 0.5 { 2. * x * x } else { 1. - (-2. * x + 2.).powi(2) / 2. };
    for w in frames.windows(2) {
        let (t0, a0, b0) = w[0];
        let (t1, a1, b1) = w[1];
        if t >= t0 && t <= t1 {
            let k = ease(if t1 > t0 { (t - t0) / (t1 - t0) } else { 1. });
            return (a0 + (a1 - a0) * k, b0 + (b1 - b0) * k);
        }
    }
    let last = frames[frames.len() - 1];
    (last.1, last.2)
}

pub fn searching(width: f32) -> impl IntoElement {
    let k = width / 150.;
    let h = 112. * k;
    let at = |x: f32, y: f32| (x * k, (y - 6.) * k);
    let (dx, dy) = at(112., 30.);
    let dot_r = 4.6 * k;
    let (px_, py_) = at(42., 74.);
    let (cx, cy) = (width / 2., h / 2.);
    let t = phase(Duration::from_secs(7));
    let arm = svg()
        .path("ax/art/search.svg")
        .absolute()
        .top_0()
        .left_0()
        .w(px(width))
        .h(px(h))
        .text_color(theme::text())
        .with_transformation({
            let (deg, scale) = keyframes(t, &[(0., 0., 1.), (0.22, -15., 1.05), (0.30, -13., 1.02), (0.55, 11., 1.06), (0.63, 9., 1.02), (0.82, -3., 1.), (1., 0., 1.)]);
            let a = deg.to_radians();
            let (vx, vy) = (px_ - cx, py_ - cy);
            let (rx_, ry_) = (vx * a.cos() - vy * a.sin(), vx * a.sin() + vy * a.cos());
            Transformation::rotate(radians(a))
                .with_scaling(gpui::size(scale, scale))
                .with_translation(point(px(vx - rx_ * scale), px(vy - ry_ * scale)))
        });
    let dot = div()
        .absolute()
        .size(px(dot_r * 2.))
        .rounded_full()
        .bg(theme::accent())
        .map(|el| {
            let (ox, oy) = keyframes(t, &[(0., 0., 0.), (0.18, 0., 0.), (0.28, 9., 11.), (0.50, 8., 10.), (0.62, -3., -12.), (0.84, -2., -10.), (1., 0., 0.)]);
            el.left(px(dx - dot_r + ox * k)).top(px(dy - dot_r + oy * k))
        });
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(h))
        .child(
            svg()
                .path("ax/art/search-ring.svg")
                .absolute()
                .top_0()
                .left_0()
                .w(px(width))
                .h(px(h))
                .text_color(theme::text_dim()),
        )
        .child(arm)
        .child(dot)
        .child(next_loop_frame())
}

pub fn off_air(width: f32) -> impl IntoElement {
    thread_local! {
        static TV: std::sync::Arc<gpui::Image> =
            std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, include_bytes!("../../assets/ax/art/tv.png").to_vec()));
    }
    let k = width / 413.;
    let (tx, ty) = (232. * k, 45. * k);
    let ring = |i: usize| {
        div()
            .absolute()
            .rounded_full()
            .border(theme::border_px())
            .border_color(theme::text_dim())
            .map(|el| {
                let t = (phase(Duration::from_millis(3600)) + i as f32 / 3.) % 1.;
                let d = 36. * k + t * width * 1.1;
                el.size(px(d)).left(px(tx - d / 2.)).top(px(ty - d / 2.)).opacity((1. - t) * 0.6)
            })
    };
    let dot = 22. * k;
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(531. * k))
        .child(ring(0))
        .child(ring(1))
        .child(ring(2))
        .child(gpui::img(TV.with(|t| t.clone())).absolute().top_0().left_0().w(px(width)).h(px(531. * k)))
        .child(
            div()
                .absolute()
                .size(px(dot))
                .left(px(tx - dot / 2.))
                .top(px(ty - dot / 2.))
                .rounded_full()
                .bg(theme::accent())
                .opacity(0.55 + 0.45 * (phase(Duration::from_millis(1800)) * std::f32::consts::TAU).sin().abs()),
        )
        .child(next_loop_frame())
}
