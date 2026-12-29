use gpui::{
    AnimationExt, AnyElement, BoxShadow, Div, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, ScrollHandle, SpringAnimation, SpringConfig, StatefulInteractiveElement, Styled, div,
    point, prelude::*, px,
};

use crate::images::PictureColors;
use crate::nav::{self, NavRequest};
use crate::player_view::WatchInfo;
use crate::theme;
use crate::widgets;

pub const CARD_W: f32 = 300.;
pub const LIVE_GAP_X: f32 = 24.;
pub const LIVE_GAP_Y: f32 = 28.;
pub const LIVE_WASH: f32 = 8.;
const SWELL_GROW: f32 = 5.;
const SWELL_SPRING: SpringConfig = SpringConfig::new(880., 59., 1.);
const GLOW_BLUR: f32 = 13.;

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

pub fn live_columns(width: f32) -> usize {
    let tile = |n: usize| (width - LIVE_GAP_X * n.saturating_sub(1) as f32) / n as f32;
    let mut n = (((width + LIVE_GAP_X) / (252. + LIVE_GAP_X)).round() as usize).max(1);
    while n > 1 && tile(n) < 208. {
        n -= 1;
    }
    while tile(n) > 340. && tile(n + 1) >= 208. {
        n += 1;
    }
    n
}

pub fn live_tile_width(width: f32, cols: usize) -> f32 {
    let cols = cols.max(1);
    (width - LIVE_GAP_X * (cols - 1) as f32) / cols as f32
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
        .border(theme::border_px())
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

fn card_hover_id(prefix: &'static str, id: &ElementId) -> ElementId {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    ElementId::NamedInteger(prefix.into(), h.finish())
}

fn swell_grow(progress: f32, reduce_motion: bool) -> f32 {
    if reduce_motion { 0.0 } else { SWELL_GROW * progress.clamp(0.0, 1.0) }
}

#[derive(Clone, Copy)]
struct GlowTuning {
    colored_alpha: f32,
    warm_alpha: f32,
    warm: Hsla,
}

fn glow_tuning() -> GlowTuning {
    let gold = theme::marker();
    match theme::scheme() {
        theme::Scheme::Light => GlowTuning {
            colored_alpha: 0.54,
            warm_alpha: 0.48,
            warm: Hsla { h: gold.h, s: gold.s.max(0.5), l: 0.64, a: 1.0 },
        },
        theme::Scheme::Dark => GlowTuning {
            colored_alpha: 0.42,
            warm_alpha: 0.38,
            warm: Hsla { h: gold.h, s: gold.s.max(0.5), l: 0.61, a: 1.0 },
        },
        theme::Scheme::Oled => GlowTuning {
            colored_alpha: 0.40,
            warm_alpha: 0.34,
            warm: Hsla { h: gold.h, s: gold.s.max(0.5), l: 0.60, a: 1.0 },
        },
    }
}

struct GlowSource {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    shadow: BoxShadow,
}

fn glow_sources(colors: Option<PictureColors>, progress: f32, w: f32, h: f32) -> Vec<GlowSource> {
    if progress <= 0.0 {
        return Vec::new();
    }
    let p = progress.clamp(0.0, 1.0);
    let tuning = glow_tuning();
    let blur = GLOW_BLUR * p;
    let edge = 3.0;
    let bar = 40.0;
    let corner = 48.0;
    let side_w = (w * 0.62).max(corner * 1.2);
    let side_h = (h * 0.62).max(corner * 1.2);
    let top = (w - side_w) / 2.;
    let side_top = (h - side_h) / 2.;
    let regions = [
        (colors.and_then(|c| c.top), top, edge, side_w, bar),
        (colors.and_then(|c| c.top_right), w - edge - corner, edge, corner, corner),
        (colors.and_then(|c| c.right), w - edge - bar, side_top, bar, side_h),
        (colors.and_then(|c| c.bottom_right), w - edge - corner, h - edge - corner, corner, corner),
        (colors.and_then(|c| c.bottom), top, h - edge - bar, side_w, bar),
        (colors.and_then(|c| c.bottom_left), edge, h - edge - corner, corner, corner),
        (colors.and_then(|c| c.left), edge, side_top, bar, side_h),
        (colors.and_then(|c| c.top_left), edge, edge, corner, corner),
    ];
    regions
        .into_iter()
        .map(|(color, left, top, width, height)| {
            let (color, alpha) = match color {
                Some(color) => (color, tuning.colored_alpha),
                None => (tuning.warm, tuning.warm_alpha),
            };
            GlowSource {
                left,
                top,
                width,
                height,
                shadow: BoxShadow {
                    color: color.opacity(alpha * p),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(blur),
                    spread_radius: px(0.),
                    inset: false,
                },
            }
        })
        .collect()
}

fn swell_thumb(
    hovered: bool,
    reduce_motion: bool,
    w: f32,
    h: f32,
    url: String,
    border: Hsla,
) -> impl IntoElement {
    let colors = crate::images::picture_colors(&url);
    let target: f32 = if hovered { 1.0 } else { 0.0 };
    let radius = theme::radius_md();
    let bw = theme::border_w();
    let empty = url.is_empty();
    let animation = SpringAnimation::new(SWELL_SPRING).to(target).with_epsilon(0.003);
    div()
        .relative()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .with_spring("swell", animation, move |frame, value| {
            let p = value.clamp(0.0, 1.0);
            let grow = swell_grow(value, reduce_motion);
            let inset = -(grow * 0.5);
            let r = radius + px(grow * 0.5);
            let mut glow = div().absolute().left(px(inset)).top(px(inset)).right(px(inset)).bottom(px(inset));
            for source in glow_sources(colors, p, w + grow, h + grow) {
                glow = glow.child(
                    div()
                        .absolute()
                        .left(px(source.left))
                        .top(px(source.top))
                        .w(px(source.width))
                        .h(px(source.height))
                        .rounded(r)
                        .shadow(vec![source.shadow]),
                );
            }
            let thumb = div()
                .absolute()
                .left(px(inset))
                .top(px(inset))
                .right(px(inset))
                .bottom(px(inset))
                .rounded(r)
                .overflow_hidden()
                .bg(theme::well())
                .border(theme::border_px())
                .border_color(border)
                .when(!empty, |d| d.child(widgets::framed_img(url.clone(), r, bw)));
            frame.child(glow).child(thumb)
        })
}

pub fn stream_card(
    id: impl Into<ElementId>,
    info: WatchInfo,
    viewers: u64,
    uptime: String,
    reduce_motion: bool,
) -> gpui::Stateful<gpui::Div> {
    let id: ElementId = id.into();
    let hover_id = card_hover_id("swell-card", &id);
    let hovered = crate::hover::is(&hover_id);
    let card_w = fit_column(CARD_W);
    let watch = info.clone();
    let profile = info.channel_login.clone();
    let meta = if uptime.is_empty() { format!("{} watching", widgets::format_count(viewers)) } else { format!("{} watching · {uptime}", widgets::format_count(viewers)) };
    let card = div()
        .id(id)
        .w(px(card_w))
        .flex()
        .flex_col()
        .gap_2()
        .cursor_pointer()
        .child(swell_thumb(hovered, reduce_motion, card_w, card_w * 9. / 16., info.thumbnail.clone(), theme::border()))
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
        .child(widgets::mono(10.5).text_color(theme::text_dim()).child(meta))
        .map(|d| nav::middle_click_new_tab(d, watch.clone()))
        .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Watch(watch.clone())));
    crate::hover::track(card, hover_id)
}

pub fn live_stream_card(
    ix: usize,
    info: WatchInfo,
    viewers: u64,
    width: f32,
    focus: Option<gpui::FocusHandle>,
    focused: bool,
    reduce_motion: bool,
) -> gpui::Stateful<Div> {
    let card_id: ElementId = ("browse-live", ix).into();
    let hover_id = card_hover_id("swell-card", &card_id);
    let hovered = crate::hover::is(&hover_id);
    let watch = info.clone();
    let profile = info.channel_login.clone();
    let thumb_h = width * 9. / 16.;
    let border = if focused { theme::accent() } else { theme::border() };
    let name = div()
        .id("name")
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .cursor_pointer()
        .child(widgets::display_name(&info.channel_name, 18.).line_height(px(23.)).text_color(theme::text()))
        .hover(|s| s.underline())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            nav::navigate(cx, NavRequest::Profile(profile.clone()));
        });
    let category = if info.game.trim().is_empty() {
        div()
            .child(widgets::mono(10.5).line_height(px(15.)).text_color(theme::text_dim()).child("no category"))
            .into_any_element()
    } else {
        let target = info.game.clone();
        div()
            .id("game")
            .min_w_0()
            .cursor_pointer()
            .text_color(theme::text_dim())
            .hover(|s| s.underline().text_color(theme::text()))
            .child(
                widgets::fit_text("game", info.game.to_lowercase(), 1)
                    .font_family(theme::mono_font())
                    .text_size(px(10.5))
                    .line_height(px(15.)),
            )
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                nav::navigate(cx, NavRequest::Category(target.clone()));
            })
            .into_any_element()
    };
    let card = div()
        .id(card_id)
        .relative()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(width))
        .cursor_pointer()
        .when_some(focus, |d, f| d.track_focus(&f))
        .map(|d| nav::middle_click_new_tab(d, info.clone()))
        .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Watch(watch.clone())))
        .when(focused, |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(-LIVE_WASH))
                    .left(px(-LIVE_WASH))
                    .right(px(-LIVE_WASH))
                    .bottom(px(-LIVE_WASH))
                    .rounded(px(12.))
                    .bg(theme::accent_soft()),
            )
        })
        .child(swell_thumb(hovered, reduce_motion, width, thumb_h, info.thumbnail.clone(), border))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .pt(px(9.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(name)
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .relative()
                                .top(px(3.))
                                .items_center()
                                .gap(px(5.))
                                .child(div().size(px(5.)).rounded_full().bg(theme::live()))
                                .child(widgets::mono(10.5).line_height(px(14.)).text_color(theme::text()).child(widgets::format_count(viewers))),
                        ),
                )
                .child(
                    widgets::fit_text("title", info.title.clone(), 1)
                        .font_family(theme::mono_font())
                        .text_size(px(11.5))
                        .line_height(px(16.))
                        .text_color(theme::text_muted()),
                )
                .child(category),
        )
        .when(focused, |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(-LIVE_WASH))
                    .left(px(-LIVE_WASH))
                    .right(px(-LIVE_WASH))
                    .bottom(px(-LIVE_WASH))
                    .rounded(px(12.))
                    .border(px(2.))
                    .border_color(theme::accent()),
            )
        });
    crate::hover::track(card, hover_id)
}

pub fn page_scrolled(id: &'static str, scroll: &ScrollHandle, children: impl IntoIterator<Item = AnyElement>) -> Div {
    div().relative().size_full().child(
        div()
            .id(id)
            .absolute()
            .inset_0()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .flex()
            .flex_col()
            .items_center()
            .children(children),
    )
}

#[derive(Clone)]
pub struct StreamerMenu {
    pub position: gpui::Point<gpui::Pixels>,
    pub login: String,
    pub name: String,
    pub live: Option<WatchInfo>,
    pub user_id: Option<String>,
}

type MenuAction = std::rc::Rc<dyn Fn(&mut gpui::App)>;

pub fn render_streamer_menu(
    id: &'static str,
    menu: StreamerMenu,
    on_dismiss: impl Fn(&mut gpui::App) + 'static,
    cx: &gpui::App,
) -> gpui::AnyElement {
    let dismiss: MenuAction = std::rc::Rc::new(on_dismiss);
    let login = menu.login.to_lowercase();
    let display = if menu.name.is_empty() { login.clone() } else { menu.name.clone() };
    let mut items: Vec<(&'static str, String, MenuAction)> = Vec::new();
    if let Some(info) = menu.live {
        let w = info.clone();
        items.push(("play", "Watch".into(), std::rc::Rc::new(move |cx| nav::navigate(cx, NavRequest::Watch(w.clone())))));
        let nt = info.clone();
        items.push(("plus", "Open in new tab".into(), std::rc::Rc::new(move |cx| nav::navigate(cx, NavRequest::WatchInNewTab(nt.clone())))));
        let l = login.clone();
        items.push(("grid", "Add to multistream".into(), std::rc::Rc::new(move |cx| nav::navigate(cx, NavRequest::AddStream(l.clone())))));
        let l = login.clone();
        items.push(("message", "Open chat in new tab".into(), std::rc::Rc::new(move |cx| nav::navigate(cx, NavRequest::OpenChatTab(l.clone())))));
        let l = login.clone();
        items.push((
            "user",
            format!("Open {}'s channel", widgets::shorten_name(&display)),
            std::rc::Rc::new(move |cx| nav::navigate(cx, NavRequest::Profile(l.clone()))),
        ));
    } else {
        let l = login.clone();
        items.push(("message", "Open chat in new tab".into(), std::rc::Rc::new(move |cx| nav::navigate(cx, NavRequest::OpenChatTab(l.clone())))));
        let l = login.clone();
        items.push((
            "user",
            format!("Open {}'s channel", widgets::shorten_name(&display)),
            std::rc::Rc::new(move |cx| nav::navigate(cx, NavRequest::Profile(l.clone()))),
        ));
        let l = login.clone();
        items.push(("play", "Try live".into(), std::rc::Rc::new(move |cx| nav::navigate(cx, NavRequest::Watch(WatchInfo::live(&l))))));
    }
    if let Some(uid) = menu.user_id {
        let app_state = crate::state::AppState::global(cx);
        let state = app_state.read(cx);
        if state.is_following(&uid) {
            let fav = state.settings.following.section_of(&uid) == crate::settings::FollowSection::Favorites;
            items.push((
                "star",
                if fav { "Unpin from favorites" } else { "Pin to favorites" }.into(),
                std::rc::Rc::new(move |cx| {
                    let uid = uid.clone();
                    app_state.update(cx, |s, cx| s.update_settings(cx, |st| st.following.toggle_favorite(&uid)));
                }),
            ));
        }
    }
    let url = format!("https://www.twitch.tv/{login}");
    items.push((
        "external",
        "Copy channel link".into(),
        std::rc::Rc::new(move |cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()))),
    ));
    let content = div()
        .flex()
        .flex_col()
        .min_w(px(210.))
        .children(items.into_iter().enumerate().map(|(i, (icon_name, label, action))| {
            let dismiss = dismiss.clone();
            widgets::menu_item((id, i), icon_name, label, move |_, _, cx| {
                dismiss(cx);
                action(cx);
            })
        }));
    widgets::Popover::new(id, content)
        .position(menu.position)
        .priority(theme::z::MENU)
        .padding(px(theme::spacing::POPOVER_MENU_PAD))
        .on_dismiss(move |_, _, cx| dismiss(cx))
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
        .child(
            widgets::mono(10.5)
                .text_color(theme::text_dim())
                .child(if viewers > 0 { format!("{} watching", widgets::format_count(viewers)) } else { "twitch category".to_string() }),
        )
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
                .when(!subtitle.is_empty(), |d| d.child(widgets::mono(12.5).pt_1().text_color(theme::text_muted()).child(subtitle.to_lowercase()))),
        )
        .child(beside)
        .child(div().flex_1())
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
            .cursor_pointer()
            .hover(|s| s.bg(theme::hover()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduced_motion_shows_the_glow_without_growing_the_picture() {
        assert_eq!(swell_grow(1.0, true), 0.0);
        assert!((swell_grow(1.0, false) - 5.0).abs() < 1e-6);
        assert_eq!(swell_grow(0.0, false), 0.0);
        assert!(glow_sources(None, 0.0, 255.0, 143.0).is_empty());
        let glow = glow_sources(None, 1.0, 255.0, 143.0);
        assert_eq!(glow.len(), 8);
        assert!(glow.iter().all(|s| s.shadow.color.a > 0.0 && !s.shadow.inset));
        let early = glow_sources(None, 0.4, 255.0, 143.0);
        assert!(glow[0].shadow.blur_radius > early[0].shadow.blur_radius);
    }

    #[test]
    fn glow_colors_sit_on_their_own_side() {
        let purple = Hsla { h: 0.78, s: 0.6, l: 0.55, a: 1.0 };
        let brown = Hsla { h: 0.07, s: 0.6, l: 0.5, a: 1.0 };
        let colors = PictureColors {
            top: None,
            right: Some(purple),
            bottom: None,
            left: Some(brown),
            top_left: None,
            top_right: None,
            bottom_right: None,
            bottom_left: None,
        };
        let glow = glow_sources(Some(colors), 1.0, 255.0, 143.0);
        assert!((glow[2].shadow.color.h - 0.78).abs() < 1e-4);
        assert!(glow[2].left > 200.0);
        assert!((glow[6].shadow.color.h - 0.07).abs() < 1e-4);
        assert!(glow[6].left < 10.0);
    }

    #[test]
    fn live_grid_columns_follow_the_page_width() {
        for (width, cols) in [(808., 3), (952., 4), (1064., 4), (612., 2), (756., 3), (448., 2), (393., 1), (352., 1), (108., 1)] {
            assert_eq!(live_columns(width), cols, "{width}px");
            let tile = live_tile_width(width, cols);
            let total = tile * cols as f32 + LIVE_GAP_X * (cols.saturating_sub(1)) as f32;
            assert!((total - width).abs() < 0.01, "{width}px tiles total {total}");
        }
        assert!((live_tile_width(808., 3) - 253.33).abs() < 0.01);
    }
}
