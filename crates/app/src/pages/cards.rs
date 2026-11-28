use gpui::{
    ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};

use crate::nav::{self, NavRequest};
use crate::player_view::WatchInfo;
use crate::theme;
use crate::widgets;

pub const CARD_W: f32 = 300.;

static PAGE_W: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn set_page_width(w: f32) {
    PAGE_W.store(w.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

fn page_width() -> f32 {
    match f32::from_bits(PAGE_W.load(std::sync::atomic::Ordering::Relaxed)) {
        w if w > 0. => w,
        _ => 1160.,
    }
}

pub fn page_at_least(w: f32) -> bool {
    page_width() >= w
}

pub fn side_pad() -> f32 {
    (20. + (page_width() - 400.) * 28. / 300.).clamp(20., 48.)
}

pub fn column_width() -> f32 {
    page_width().min(1160.) - 2. * side_pad()
}

pub fn heading_size(size: f32) -> f32 {
    if column_width() >= 520. { size } else { (size * 0.75).round() }
}

pub fn fit_column(w: f32) -> f32 {
    w.min(column_width())
}

fn thumb_frame(url: String, w: f32, h: f32, group: &'static str) -> gpui::Div {
    let radius = theme::radius_md();
    div()
        .relative()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .rounded(radius)
        .overflow_hidden()
        .bg(theme::well())
        .border(px(theme::border_w()))
        .border_color(theme::border())
        .group_hover(group, |s| s.border_color(theme::text()))
        .when(!url.is_empty(), |d| d.child(widgets::framed_img(url, radius, theme::border_w())))
}

fn thumb_inner() -> gpui::Pixels {
    theme::inner_radius(theme::radius_md(), theme::border_w())
}

fn corner_label(text: String) -> gpui::Div {
    widgets::media_label(text)
}

fn mono(size: f32) -> gpui::Div {
    div().font_family(theme::mono_font()).text_size(px(size))
}

pub fn stream_card(id: impl Into<ElementId>, info: WatchInfo, viewers: u64, uptime: String) -> gpui::AnyElement {
    let id: ElementId = id.into();
    let card_w = fit_column(CARD_W);
    let watch = info.clone();
    let profile = info.channel_login.clone();
    let meta = if uptime.is_empty() { format!("{} watching", widgets::format_count(viewers)) } else { format!("{} watching · {uptime}", widgets::format_count(viewers)) };
    div()
        .id(id)
        .w(px(card_w))
        .flex()
        .flex_col()
        .gap_2()
        .cursor_pointer()
        .group("stream-card")
        .child(thumb_frame(info.thumbnail.clone(), card_w, card_w * 9. / 16., "stream-card"))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .pt_1()
                .child(
                    div()
                        .id("name")
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(widgets::display_name(&info.channel_name, 19.).text_color(theme::text()))
                        .hover(|s| s.underline())
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            nav::navigate(cx, NavRequest::Profile(profile.clone()))
                        }),
                )
                .child(widgets::fit_text("game", info.game.to_lowercase(), 1).font_family(theme::mono_font()).text_size(px(10.5)).flex_none().max_w(px(130.)).text_color(theme::text_dim())),
        )
        .child(widgets::fit_text("title", info.title.clone(), 1).font_family(theme::mono_font()).text_size(px(11.5)).text_color(theme::text_muted()))
        .child(mono(10.5).text_color(theme::text_dim()).child(meta))
        .map(|d| nav::middle_click_new_tab(d, watch.clone()))
        .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Watch(watch.clone())))
        .into_any_element()
}

pub fn media_card(
    id: impl Into<ElementId>,
    thumb: String,
    badge: String,
    title: String,
    subtitle: String,
    progress: Option<f32>,
    info: WatchInfo,
) -> impl IntoElement {
    let w = fit_column(280.);
    div()
        .id(id)
        .w(px(w))
        .flex()
        .flex_col()
        .gap_1p5()
        .cursor_pointer()
        .group("media-card")
        .child(
            thumb_frame(thumb, w, w * 9. / 16., "media-card")
                .child(div().absolute().bottom_2().right_2().child(corner_label(badge)))
                .when_some(progress, |d, p| {
                    d.child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .right_0()
                            .h(px(3.))
                            .rounded_b(thumb_inner())
                            .bg(theme::overlay())
                            .child(div().h_full().w(gpui::relative(p.clamp(0.0, 1.0))).rounded_bl(thumb_inner()).bg(theme::accent())),
                    )
                }),
        )
        .child(widgets::fit_text("title", title, 2).text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme::text()))
        .child(widgets::fit_text("subtitle", subtitle, 1).text_xs().text_color(theme::text_muted()))
        .map(|d| nav::middle_click_new_tab(d, info.clone()))
        .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Watch(info.clone())))
}

pub fn category_card(id: impl Into<ElementId>, name: String, box_art: String, viewers: u64) -> impl IntoElement {
    let target = name.clone();
    let w = fit_column(138.);
    div()
        .id(id)
        .w(px(w))
        .flex()
        .flex_col()
        .gap_1p5()
        .cursor_pointer()
        .group("category-card")
        .child(thumb_frame(box_art, w, w * 184. / 138., "category-card"))
        .child(widgets::fit_text("name", name.to_lowercase(), 1).font_family(theme::mono_font()).text_size(px(12.)).text_color(theme::text()))
        .child(mono(10.5).text_color(theme::text_dim()).child(format!("{} watching", widgets::format_count(viewers))))
        .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Category(target.clone())))
}

pub fn page(id: &'static str, content: impl IntoElement) -> gpui::Div {
    div()
        .relative()
        .size_full()
        .child(div().id(id).absolute().inset_0().overflow_y_scroll().flex().flex_col().items_center().child(content))
}

pub fn content() -> gpui::Div {
    div().relative().w_full().max_w(px(1160.)).flex().flex_col().gap_10().px(px(side_pad())).pt_10().pb_16()
}

pub fn header(title: impl Into<gpui::SharedString>, subtitle: impl Into<gpui::SharedString>) -> gpui::Div {
    header_with(title, subtitle, gpui::Empty)
}

pub fn header_with(
    title: impl Into<gpui::SharedString>,
    subtitle: impl Into<gpui::SharedString>,
    beside: impl IntoElement,
) -> gpui::Div {
    let subtitle: gpui::SharedString = subtitle.into();
    div()
        .flex()
        .flex_wrap()
        .items_end()
        .gap_4()
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap_1()
                .child(widgets::page_title(title))
                .when(!subtitle.is_empty(), |d| d.child(mono(12.5).pt_1().text_color(theme::text_muted()).child(subtitle.to_lowercase()))),
        )
        .child(beside)
        .child(div().flex_1())
        .pb_6()
        .border_b_1()
        .border_color(theme::border())
}

pub fn greeting(page: &str, line: String, subtitle: impl Into<gpui::SharedString>) -> gpui::Div {
    let subtitle: gpui::SharedString = subtitle.into();
    div()
        .flex()
        .flex_wrap()
        .items_end()
        .gap_4()
        .pb_6()
        .border_b_1()
        .border_color(theme::border())
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .mr_auto()
                .gap_2()
                .child(mono(11.).text_color(theme::text_dim()).child(format!("other.place / {}", page.to_lowercase())))
                .child(widgets::display_text(line, heading_size(42.)).text_color(theme::text()))
                .child(mono(12.5).pt_1().text_color(theme::text_muted()).child(subtitle.to_lowercase())),
        )
}

pub fn time_of_day() -> &'static str {
    use chrono::Timelike;
    match chrono::Local::now().hour() {
        5..=11 => "good morning",
        12..=16 => "good afternoon",
        17..=21 => "good evening",
        _ => "up late",
    }
}

pub fn tag_chips(tags: &[String]) -> gpui::Div {
    div().flex().flex_wrap().gap_1().children(tags.iter().map(|t| widgets::chip(t.clone())))
}

pub fn social_links(id: &'static str, links: &[twitch::gql::SocialLink]) -> gpui::Div {
    div().flex().flex_wrap().gap_2().children(links.iter().enumerate().map(|(i, l)| {
        let url = l.url.clone();
        div()
            .id((id, i))
            .flex()
            .items_center()
            .gap_2()
            .px_2p5()
            .py_1p5()
            .rounded(theme::radius_sm())
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface_2())
            .cursor_pointer()
            .hover(|s| s.bg(theme::surface_3()))
            .child(widgets::icon("external").size(px(13.)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_sm().text_color(theme::text()).child(l.title.clone()))
                    .child(div().text_xs().text_color(theme::text_dim()).child(short_url(&l.url))),
            )
            .on_click(move |_, _, cx| cx.open_url(&url))
    }))
}

fn short_url(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    rest.trim_end_matches('/').to_string()
}
