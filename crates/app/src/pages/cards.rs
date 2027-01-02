use gpui::{
    AnyElement, Div, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    ScrollHandle, StatefulInteractiveElement, Styled, div, prelude::*, px,
};

use crate::nav::{self, NavRequest};
use crate::player_view::WatchInfo;
use crate::theme;
use crate::widgets;

pub const CARD_W: f32 = 300.;
pub const LIVE_GAP_X: f32 = 24.;
pub const LIVE_GAP_Y: f32 = 28.;
pub const LIVE_WASH: f32 = 8.;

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

pub fn stream_card(id: impl Into<ElementId>, info: WatchInfo, viewers: u64, uptime: String) -> gpui::Stateful<gpui::Div> {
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
                .child(widgets::fit_text("game", info.game.to_lowercase(), 1).font_family(theme::mono_font()).text_size(px(theme::text::SM)).flex_none().max_w(px(130.)).text_color(theme::text_dim())),
        )
        .child(widgets::fit_text("title", info.title.clone(), 1).font_family(theme::mono_font()).text_size(px(theme::text::MD)).text_color(theme::text_muted()))
        .child(widgets::mono(theme::text::SM).text_color(theme::text_dim()).child(meta))
        .map(|d| nav::middle_click_new_tab(d, watch.clone()))
        .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Watch(watch.clone())))
}

pub fn live_stream_card(
    ix: usize,
    info: WatchInfo,
    viewers: u64,
    width: f32,
    focus: Option<gpui::FocusHandle>,
    focused: bool,
) -> gpui::Stateful<Div> {
    let watch = info.clone();
    let profile = info.channel_login.clone();
    let radius = theme::radius_md();
    let thumb_h = width * 9. / 16.;
    let wash = div()
        .absolute()
        .top(px(-LIVE_WASH))
        .left(px(-LIVE_WASH))
        .right(px(-LIVE_WASH))
        .bottom(px(-LIVE_WASH))
        .rounded(px(12.))
        .border(px(2.))
        .border_color(if focused { theme::accent() } else { gpui::transparent_black() })
        .bg(if focused { theme::accent_soft() } else { gpui::transparent_black() })
        .when(!focused, |d| d.group_hover("live-tile", |s| s.bg(theme::hover())));
    let thumb = div()
        .relative()
        .w(px(width))
        .h(px(thumb_h))
        .flex_none()
        .rounded(radius)
        .overflow_hidden()
        .bg(theme::well())
        .border(theme::border_px())
        .border_color(if focused { theme::accent() } else { theme::border() })
        .when(!focused, |d| d.group_hover("live-tile", |s| s.border_color(theme::text())))
        .when(!info.thumbnail.is_empty(), |d| d.child(widgets::framed_img(info.thumbnail.clone(), radius, theme::border_w())));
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
            .child(widgets::mono(theme::text::SM).line_height(px(15.)).text_color(theme::text_dim()).child("no category"))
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
                    .text_size(px(theme::text::SM))
                    .line_height(px(15.)),
            )
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                nav::navigate(cx, NavRequest::Category(target.clone()));
            })
            .into_any_element()
    };
    div()
        .id(("browse-live", ix))
        .relative()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(width))
        .cursor_pointer()
        .group("live-tile")
        .when_some(focus, |d, f| d.track_focus(&f))
        .map(|d| nav::middle_click_new_tab(d, info.clone()))
        .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Watch(watch.clone())))
        .child(wash)
        .child(thumb)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(theme::spacing::GAP_XS))
                .pt_2()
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
                                .items_center()
                                .gap(px(theme::spacing::GAP_XS))
                                .child(div().size(px(5.)).rounded_full().bg(theme::live()))
                                .child(widgets::mono(theme::text::SM).line_height(px(15.)).text_color(theme::text()).child(widgets::format_count(viewers))),
                        ),
                )
                .child(
                    widgets::fit_text("title", info.title.clone(), 1)
                        .font_family(theme::mono_font())
                        .text_size(px(theme::text::MD))
                        .line_height(px(16.))
                        .text_color(theme::text_muted()),
                )
                .child(category),
        )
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

pub fn media_columns(width: f32) -> (usize, f32) {
    let gap = 16.;
    let tile = |n: usize| (width - gap * n.saturating_sub(1) as f32) / n as f32;
    let mut n = (((width + gap) / (280. + gap)).round() as usize).max(1);
    while n > 1 && tile(n) < 208. {
        n -= 1;
    }
    while tile(n) > 340. {
        n += 1;
    }
    (n, tile(n))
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
    media_card_w(id, thumb, badge, title, subtitle, progress, info, fit_column(280.))
}

pub fn media_card_w(
    id: impl Into<ElementId>,
    thumb: String,
    badge: String,
    title: String,
    subtitle: String,
    progress: Option<f32>,
    info: WatchInfo,
    w: f32,
) -> impl IntoElement {
    div()
        .id(id)
        .w(px(w))
        .flex()
        .flex_col()
        .gap_2()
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
        .child(widgets::fit_text("title", title, 2).text_size(px(theme::text::LG)).font_weight(FontWeight::SEMIBOLD).text_color(theme::text()))
        .child(widgets::fit_text("subtitle", subtitle, 1).text_size(px(theme::text::MD)).text_color(theme::text_muted()))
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
        .gap_2()
        .cursor_pointer()
        .group("category-card")
        .child(thumb_frame(box_art, w, w * 184. / 138., "category-card"))
        .child(widgets::fit_text("name", name.to_lowercase(), 1).font_family(theme::mono_font()).text_size(px(theme::text::MD)).text_color(theme::text()))
        .child(
            widgets::mono(theme::text::SM)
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
                .when(!subtitle.is_empty(), |d| d.child(widgets::mono(theme::text::MD).pt_1().text_color(theme::text_muted()).child(subtitle.to_lowercase()))),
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
            .px_2()
            .py_1()
            .rounded(theme::radius_sm())
            .cursor_pointer()
            .hover(|s| s.bg(theme::hover()))
            .child(widgets::icon("external").size(px(theme::icon_size::SM)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(theme::text::LG)).text_color(theme::text()).child(l.title.clone()))
                    .child(div().text_size(px(theme::text::MD)).text_color(theme::text_dim()).child(short_url(&l.url))),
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
