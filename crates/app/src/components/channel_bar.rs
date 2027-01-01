use gpui::{
    AnyElement, App, Div, ElementId, InteractiveElement, ParentElement, Pixels, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};

use crate::nav::{self, NavRequest};
use crate::theme;
use crate::widgets::{self, Tooltip};

/// Data for rendering a channel identity and statistics bar across Watch and TV pages.
pub struct ChannelInfo {
    pub id_prefix: &'static str,
    pub login: String,
    pub display_name: String,
    pub avatar: String,
    pub is_live: bool,
    pub partner: bool,
    pub following: bool,
    pub kind_label: Option<&'static str>,
    pub title: String,
    pub game: String,
    pub tags: Vec<String>,
    pub viewers: Option<u64>,
    pub started_at: Option<String>,
    pub followers: Option<u64>,
    pub compact: bool,
}

/// Clickable channel avatar, display name, badges, 1-line title, and game/tag chips.
pub fn channel_identity(info: &ChannelInfo) -> Div {
    let prefix = info.id_prefix;
    let login = info.login.clone();
    let open_profile = move |_: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut App| {
        nav::navigate(cx, NavRequest::Profile(login.clone()))
    };
    let game = info.game.clone();
    let tags = info.tags.clone();

    div()
        .flex()
        .items_center()
        .gap_3()
        .flex_1()
        .min_w(px(240.))
        .child(
            div()
                .id(ElementId::Name(SharedString::from(format!("{prefix}-avatar"))))
                .flex_none()
                .cursor_pointer()
                .child(widgets::live_avatar(info.avatar.clone(), px(36.), info.is_live))
                .on_click(open_profile.clone()),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id(ElementId::Name(SharedString::from(format!("{prefix}-name"))))
                                .cursor_pointer()
                                .child(widgets::display_name(&info.display_name, 14.).text_color(theme::text()))
                                .hover(|s| s.opacity(0.8))
                                .on_click(open_profile),
                        )
                        .when(info.partner, |d| {
                            d.child(
                                widgets::verified(14.)
                                    .id(ElementId::Name(SharedString::from(format!("{prefix}-partner"))))
                                    .tooltip(|_, cx| Tooltip::view("Twitch partner", cx)),
                            )
                        })
                        .when(info.following, |d| {
                            d.child(
                                widgets::following_badge()
                                    .id(ElementId::Name(SharedString::from(format!("{prefix}-following"))))
                                    .tooltip(|_, cx| Tooltip::view("You follow this channel", cx)),
                            )
                        })
                        .when_some(info.kind_label, |d, k| d.child(widgets::pill(k, theme::surface_3()))),
                )
                .child(widgets::fit_text("title", info.title.clone(), 1).text_size(px(theme::text::LG)).text_color(theme::text()))
                .when(!game.is_empty() || !tags.is_empty(), |d| {
                    let g = game.clone();
                    d.child(
                        div()
                            .flex()
                            .gap_1()
                            .h(px(theme::spacing::CONTROL_SM_H))
                            .overflow_hidden()
                            .when(!game.is_empty(), |d| {
                                d.child(
                                    div()
                                        .id(ElementId::Name(SharedString::from(format!("{prefix}-game"))))
                                        .flex_none()
                                        .cursor_pointer()
                                        .child(widgets::link_chip(game.clone()))
                                        .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Category(g.clone()))),
                                )
                            })
                            .children(tags.into_iter().map(|t| widgets::chip(t).flex_none())),
                    )
                }),
        )
}

/// Statistics strip (watching count, uptime, followers) with automatic vertical dividers.
pub fn channel_figures(viewers: Option<u64>, started_at: Option<&str>, followers: Option<u64>) -> Option<Div> {
    let uptime = started_at.filter(|s| !s.is_empty()).map(widgets::uptime);
    if viewers.is_none() && uptime.is_none() && followers.is_none() {
        return None;
    }
    let mut has_prev = false;
    let mut row = div().flex().flex_none().h(px(40.));
    if let Some(v) = viewers {
        row = row.child(widgets::figure("watching", widgets::format_count(v), Some(theme::live()), false));
        has_prev = true;
    }
    if let Some(u) = uptime {
        row = row.child(widgets::figure("live for", u, None, has_prev));
        has_prev = true;
    }
    if let Some(f) = followers {
        row = row.child(widgets::figure("followers", widgets::format_count(f), None, has_prev));
    }
    Some(row)
}

/// Shared bottom channel info bar for Watch and TV pages.
///
/// Renders the channel identity on the left and the figure strip, `before_bell` actions,
/// notification bell, and `after_bell` actions on the right.
pub fn channel_info_bar(
    info: Option<ChannelInfo>,
    before_bell: Vec<AnyElement>,
    after_bell: Vec<AnyElement>,
    cx: &App,
) -> Div {
    let compact = info.as_ref().is_some_and(|i| i.compact);
    let bar = div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap_x_4()
        .gap_y_2()
        .px_4()
        .when(compact, |d| d.py_2p5())
        .when(!compact, |d| d.py_3())
        .bg(theme::bg())
        .border_t(theme::border_px())
        .border_color(theme::border());

    let Some(info) = info else {
        return bar.child(div().flex_1());
    };

    let figures = channel_figures(info.viewers, info.started_at.as_deref(), info.followers);
    let bell_id = match info.id_prefix {
        "tv" => "tv-bell",
        _ => "watch-bell",
    };
    let bell = crate::notify::bell(bell_id, &info.login, &info.display_name, cx);

    bar.child(channel_identity(&info)).child(
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .max_w_full()
            .items_center()
            .gap_x_4()
            .gap_y_2()
            .children(figures)
            .children(before_bell)
            .child(bell)
            .children(after_bell),
    )
}
