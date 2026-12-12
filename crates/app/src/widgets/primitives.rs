use gpui::{
    AnyElement, Bounds, Div, ElementId, FontWeight, Hsla, IntoElement, ParentElement, Pixels,
    SharedString, Styled, Svg, canvas, div, point, prelude::*, px, quad, size, svg,
};

use crate::theme;

use super::ink;

pub fn img_id(prefix: &'static str, url: &str) -> ElementId {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    ElementId::NamedInteger(prefix.into(), h.finish())
}

pub fn framed_img(url: impl Into<SharedString>, frame_radius: Pixels, border: f32) -> gpui::Img {
    let url: SharedString = url.into();
    crate::images::img(url)
        .size_full()
        .rounded(theme::inner_radius(frame_radius, border))
        .object_fit(gpui::ObjectFit::Cover)
}

pub fn icon(name: &str) -> Svg {
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size_4()
        .flex_none()
        .text_color(theme::text_muted())
}

/// Monospace text container styled with `theme::mono_font()` at `size` logical pixels.
pub fn mono(size: f32) -> Div {
    div().font_family(theme::mono_font()).text_size(px(size))
}

pub fn display_text(text: impl Into<SharedString>, size: f32) -> Div {
    let t: SharedString = text.into();
    let (t, size) = (SharedString::from(t.to_lowercase()), if size < 16. { size + 3. } else { size });
    let d = div()
        .font_family(theme::display_font())
        .font_weight(theme::display_weight())
        .text_size(px(size));
    d.child(t)
}

pub fn label_text(text: impl Into<SharedString>, size: f32) -> Div {
    let t: SharedString = text.into();
    mono(size).font_weight(FontWeight::BOLD).child(SharedString::from(t.to_uppercase()))
}

pub fn panel() -> Div {
    div()
        .relative()
        .rounded(theme::radius_md())
        .bg(theme::surface())
        .border(theme::border_px())
        .border_color(theme::border())
}

pub fn lcd(text: impl Into<SharedString>) -> Div {
    mono(12.)
        .flex()
        .items_center()
        .h(px(22.))
        .text_color(theme::text_muted())
        .child(text.into())
}

pub fn media_label(text: impl Into<SharedString>) -> Div {
    mono(11.)
        .flex()
        .items_center()
        .px_1p5()
        .h(px(20.))
        .rounded(theme::radius_sm())
        .bg(theme::media_bg())
        .font_weight(FontWeight::BOLD)
        .text_color(theme::on_media())
        .child(text.into())
}

pub fn chip(text: impl Into<SharedString>) -> Div {
    let text: SharedString = text.into();
    mono(11.)
        .flex()
        .items_center()
        .px_1p5()
        .h(px(20.))
        .text_color(theme::text_muted())
        .rounded(theme::radius_sm())
        .border(theme::border_px())
        .border_color(theme::border())
        .child(SharedString::from(text.to_lowercase()))
}

pub fn link_chip(text: impl Into<SharedString>) -> Div {
    chip(text).text_color(theme::readable_on(theme::accent_hover(), theme::surface(), 4.5))
}

pub fn backdrop() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |bounds: Bounds<Pixels>, _, window, cx| {
            let pal = theme::p();
            let dot = pal.dots;
            let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let at = |x: f32, y: f32, bw: f32, bh: f32| {
                Bounds::new(point(bounds.left() + px(x), bounds.top() + px(y)), size(px(bw), px(bh)))
            };
            let screen = window.display(cx).map(|d| d.bounds().size).unwrap_or(bounds.size);
            let side = (f32::from(screen.width.max(screen.height)) * 0.8).max(640.);
            let field = at(w - side * 0.62, h - side * 0.66, side, side);
            let sf = window.scale_factor();
            let k = sf * 2.;
            let small = Bounds::new(field.origin, size(field.size.width / k, field.size.height / k));
            let o = field.origin.scale(sf);
            let up = gpui::TransformationMatrix::unit().translate(o).scale(size(k, k)).translate(field.origin.scale(-sf));
            window
                .paint_svg(small, "ax/art/topo.svg".into(), None, up, dot.opacity(if theme::is_light() { 0.16 } else { 0.11 }), cx)
                .ok();
            let unit = side / 118.;
            let r = 8.8 * unit;
            let dot_at = at(w - side * 0.62 + (89.2 + 6.) * unit - r, h - side * 0.66 + (56.9 - 0.3) * unit - r, r * 2., r * 2.);
            window.paint_quad(quad(dot_at, px(r), theme::accent().opacity(0.22), px(0.), gpui::transparent_black(), Default::default()));
        },
    )
    .absolute()
    .inset_0()
}

fn avatar_inner(url: SharedString, size: Pixels) -> Div {
    div()
        .size_full()
        .rounded_full()
        .overflow_hidden()
        .bg(theme::well())
        .when(!url.is_empty(), |d| {
            d.child(crate::images::img(sized_picture(&url, size)).size_full().rounded_full().object_fit(gpui::ObjectFit::Cover))
        })
}

fn sized_picture(url: &SharedString, size: Pixels) -> SharedString {
    if !url.contains("static-cdn.jtvnw.net/") || !url.contains("profile_image") {
        return url.clone();
    }
    let want = match f32::from(size) {
        s if s <= 35. => "70x70",
        s if s <= 75. => "150x150",
        _ => "300x300",
    };
    let Some(dot) = url.rfind('.') else { return url.clone() };
    let Some(dash) = url[..dot].rfind('-') else { return url.clone() };
    let dims = &url[dash + 1..dot];
    if !matches!(dims, "28x28" | "50x50" | "70x70" | "150x150" | "300x300" | "600x600") || dims == want {
        return url.clone();
    }
    format!("{}{want}{}", &url[..dash + 1], &url[dot..]).into()
}

pub fn avatar(url: impl Into<SharedString>, size: Pixels) -> Div {
    div()
        .size(size)
        .flex_none()
        .rounded_full()
        .border(theme::border_px())
        .border_color(theme::border())
        .child(avatar_inner(url.into(), size))
}

pub fn portrait(url: impl Into<SharedString>, size: Pixels, live: bool) -> Div {
    let ring = if live { theme::live() } else { theme::border() };
    div()
        .relative()
        .size(size)
        .flex_none()
        .rounded_full()
        .border(theme::border_px())
        .border_color(ring)
        .bg(theme::bg())
        .p(px(5.))
        .child(avatar_inner(url.into(), size))
        .when(live, |d| {
            d.child(
                div().absolute().left_0().right_0().bottom(px(-8.)).flex().justify_center().child(
                    mono(9.5)
                        .flex()
                        .items_center()
                        .h(px(16.))
                        .px(px(6.))
                        .bg(theme::live())
                        .text_color(theme::on_media())
                        .child("live"),
                ),
            )
        })
}

pub fn live_avatar(url: impl Into<SharedString>, size: Pixels, live: bool) -> Div {
    let url: SharedString = url.into();
    if !live {
        return avatar(url, size);
    }
    div()
        .size(size)
        .flex_none()
        .rounded_full()
        .border(px(theme::border_w() + 0.5))
        .border_color(theme::live())
        .p(px(1.))
        .child(avatar_inner(url, size))
}

pub fn section_title(text: impl Into<SharedString>) -> Div {
    let text: SharedString = text.into();
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(mono(11.).flex_none().text_color(theme::text_muted()).child(SharedString::from(text.to_uppercase())))
        .child(div().flex_1().h(theme::border_px()).bg(theme::border()))
}

pub fn page_title(text: impl Into<SharedString>) -> Div {
    let text: SharedString = text.into();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(mono(11.).text_color(theme::text_dim()).child(SharedString::from(format!("other.place / {}", text.to_lowercase()))))
        .child(display_text(text, crate::pages::cards::heading_size(38.)).text_color(theme::text()))
}

pub fn empty_state(text: impl Into<SharedString>) -> Div {
    empty_state_with(ink::searching(210.), text.into())
}

pub fn empty_state_with(art: impl IntoElement, text: impl Into<SharedString>) -> Div {
    let text: SharedString = text.into();
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_4()
        .py_10()
        .child(art)
        .map(|d| {
            let lower = text.to_lowercase();
            match lower.split_once(". ") {
                Some((head, rest)) => d
                    .child(display_text(format!("{head}."), 20.).text_center().text_color(theme::text_muted()))
                    .child(mono(11.5).max_w(px(280.)).line_height(px(18.)).text_center().text_color(theme::text_dim()).child(rest.to_string())),
                None => d.child(display_text(lower, 20.).text_center().text_color(theme::text_muted())),
            }
        })
}

/// Unified 16px bordered monospace badge/pill primitive with contrast-safe tinting
/// and an optional leading indicator (dot or icon).
pub fn badge(lead: Option<AnyElement>, text: impl Into<SharedString>, color: impl Into<Hsla>) -> Div {
    let color: Hsla = color.into();
    let tint = if color.s < 0.15 { theme::text_muted() } else { theme::readable_on(color, theme::bg(), 4.5) };
    mono(10.)
        .flex()
        .flex_none()
        .items_center()
        .when(lead.is_some(), |d| d.gap(px(4.)))
        .px(px(5.))
        .h(px(16.))
        .rounded(theme::radius_sm())
        .border(theme::border_px())
        .border_color(tint.opacity(0.6))
        .text_color(tint)
        .children(lead)
        .child(SharedString::from(text.into().to_lowercase()))
}

pub fn pill(text: impl Into<SharedString>, color: impl Into<Hsla>) -> Div {
    badge(None, text, color)
}

pub fn figure(label: &'static str, value: String, tint: Option<Hsla>, divider: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .justify_center()
        .gap_0p5()
        .w(px(88.))
        .flex_none()
        .px_3()
        .h_full()
        .when(divider, |d| d.border_l(theme::border_px()).border_color(theme::border()))
        .child(display_text(label, 8.).text_color(theme::text_dim()))
        .child(
            mono(16.)
                .flex()
                .items_center()
                .gap_1p5()
                .line_height(px(18.))
                .text_color(theme::text())
                .when_some(tint, |d, c| d.child(div().size(px(6.)).rounded_full().bg(c)))
                .child(value),
        )
}

pub fn following_badge() -> Div {
    let ink = theme::readable_on(theme::accent(), theme::bg(), 4.5);
    badge(Some(icon("heart-filled").size(px(8.)).text_color(ink).into_any_element()), "following", theme::accent())
}

pub fn verified(size: f32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded_full()
        .bg(theme::accent())
        .child(icon("check").size(px(size * 0.66)).text_color(theme::on_accent()))
}

pub fn live_badge() -> Div {
    badge(Some(div().size(px(5.)).rounded_full().bg(theme::live()).into_any_element()), "live", theme::live())
}
