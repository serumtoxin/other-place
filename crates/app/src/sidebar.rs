use gpui::{
    Context, Div, Entity, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};

use crate::nav::{self, NavRequest};
use crate::pages::cards::{self, StreamerMenu};
use crate::player_view::WatchInfo;
use crate::state::AppState;
use crate::theme;
use crate::userdata::HistoryKind;
use crate::widgets::{self, Tooltip};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ActivePage {
    Browse,
    Following,
    Tv,
    History,
    Watch,
    Other,
}

pub struct Sidebar {
    app_state: Entity<AppState>,
    menu: Option<StreamerMenu>,
    pub active: ActivePage,
    pub force_collapsed: bool,
    pub squeezed: bool,
}

impl Sidebar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let app_state = AppState::global(cx);
        cx.observe(&app_state, |_, _, cx| cx.notify()).detach();
        Self { app_state, menu: None, active: ActivePage::Browse, force_collapsed: false, squeezed: false }
    }
}

struct LiveRow {
    login: String,
    name: String,
    avatar: String,
    game: String,
    title: String,
    viewers: u64,
    thumbnail: String,
    user_id: Option<String>,
}

impl Render for Sidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_dock(cx)
    }
}

impl Sidebar {
    fn render_dock(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let state = self.app_state.read(cx);
        let collapsed = state.settings.layout.sidebar_collapsed || self.force_collapsed || self.squeezed;
        let logged_in = state.is_logged_in();
        let rows: Vec<LiveRow> = if logged_in {
            let mut live = state.live.clone();
            live.sort_by_key(|s| std::cmp::Reverse(s.viewer_count));
            let f = &state.settings.following;
            if !f.sort_by_viewers {
                live.sort_by_key(|s| f.rank(&s.user_id));
            }
            live.into_iter()
                .map(|s| LiveRow {
                    avatar: state.users.get(&s.user_id).map(|u| u.profile_image_url.clone()).unwrap_or_default(),
                    thumbnail: s.thumbnail(440, 248),
                    login: s.user_login,
                    name: s.user_name,
                    game: s.game_name,
                    title: s.title,
                    viewers: s.viewer_count,
                    user_id: Some(s.user_id),
                })
                .collect()
        } else {
            state
                .popular
                .iter()
                .take(15)
                .map(|s| LiveRow {
                    login: s.login.clone(),
                    name: s.display_name.clone(),
                    avatar: s.avatar.clone(),
                    game: s.game.clone(),
                    title: s.title.clone(),
                    viewers: s.viewers,
                    thumbnail: s.thumbnail.clone(),
                    user_id: None,
                })
                .collect()
        };
        self.live_index(rows, collapsed, if logged_in { "Following" } else { "Live" }, cx)
    }

    fn live_index(&self, rows: Vec<LiveRow>, collapsed: bool, title: &'static str, cx: &mut Context<Self>) -> gpui::AnyElement {
        let count = rows.len();
        let app_state = self.app_state.clone();
        let this = cx.entity();
        let menu = self.menu.clone().map(|m| {
            let this = this.clone();
            cards::render_streamer_menu(
                "sidebar-streamer-menu",
                m,
                move |cx| {
                    this.update(cx, |s, cx| {
                        s.menu = None;
                        cx.notify();
                    });
                },
                cx,
            )
        });
        let quiet = theme::readable_on(theme::text_muted(), theme::bg(), 5.0);
        let count_label = widgets::mono(10.5).text_color(quiet).child(format!("{count:02}"));
        div()
            .id("sidebar")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::bg())
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(44.))
                    .px(px(12.))
                    .when(collapsed, |d| d.justify_center().px_0())
                    .when(!collapsed, |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(widgets::display_text(title, 14.).text_color(theme::text())),
                        )
                    })
                    .child(count_label),
            )
            .child(
                div()
                    .id("live-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(rows.into_iter().enumerate().map(|(i, r)| {
                        let info = WatchInfo {
                            kind: HistoryKind::Stream,
                            id: r.login.clone(),
                            channel_login: r.login.clone(),
                            channel_name: r.name.clone(),
                            channel_id: r.user_id.clone(),
                            title: r.title.clone(),
                            game: r.game.clone(),
                            thumbnail: r.thumbnail.clone(),
                            start: 0.0,
                        };
                        let menu_login = r.login.clone();
                        let menu_name = r.name.clone();
                        let menu_uid = r.user_id.clone();
                        let menu_info = info.clone();
                        let tip_title = SharedString::from(format!("{} — {}", r.name, r.game));
                        let tip_body = SharedString::from(r.title.clone());
                        div()
                            .id(("live", i))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .flex_none()
                            .hover(|st| st.bg(theme::hover()))
                            .when(collapsed, |d| d.justify_center().size(px(40.)).mx(px(4.)).rounded_full())
                            .when(!collapsed, |d| d.h(px(52.)).mx(px(6.)).px(px(6.)).gap(px(10.)).rounded(px(6.)))
                            .child(sidebar_avatar(r.avatar, px(30.)))
                            .when(!collapsed, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .flex_1()
                                        .min_w_0()
                                        .justify_center()
                                        .gap(px(1.))
                                        .child(
                                            widgets::fit_name_quiet(r.name.to_lowercase())
                                                .min_w_0()
                                                .font_family(theme::display_font())
                                                .font_weight(theme::display_weight())
                                                .text_size(px(15.5))
                                                .line_height(px(19.))
                                                .text_color(theme::text()),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .child(
                                                    widgets::mono(10.5)
                                                        .flex_1()
                                                        .min_w_0()
                                                        .line_height(px(13.))
                                                        .text_color(quiet)
                                                        .child(widgets::fit_quiet(r.game.to_lowercase())),
                                                )
                                                .child(
                                                    widgets::mono(10.5)
                                                        .flex_none()
                                                        .line_height(px(13.))
                                                        .text_color(quiet)
                                                        .child(widgets::format_count(r.viewers)),
                                                ),
                                        ),
                                )
                            })
                            .tooltip(move |_, cx| Tooltip::with_subtitle(tip_title.clone(), tip_body.clone(), cx))
                            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.menu = Some(StreamerMenu {
                                    position: ev.position,
                                    login: menu_login.clone(),
                                    name: menu_name.clone(),
                                    live: Some(menu_info.clone()),
                                    user_id: menu_uid.clone(),
                                });
                                cx.notify();
                            }))
                            .map(|d| nav::middle_click_new_tab(d, info.clone()))
                            .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Watch(info.clone())))
                    })),
            )
            .when(!self.squeezed, |d| {
                d.child(
                    widgets::mono(10.5)
                        .id("collapse")
                        .flex()
                        .items_center()
                        .h(px(34.))
                        .px(px(12.))
                        .cursor_pointer()
                        .text_color(quiet)
                        .hover(|s| s.text_color(theme::text()))
                        .when(collapsed, |d| d.justify_center().px_0())
                        .child(if collapsed { "→" } else { "← fold" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.force_collapsed {
                                this.force_collapsed = false;
                                app_state.update(cx, |s, cx| s.update_settings(cx, |st| st.layout.sidebar_collapsed = false));
                            } else {
                                app_state.update(cx, |s, cx| s.update_settings(cx, |st| st.layout.sidebar_collapsed = !st.layout.sidebar_collapsed));
                            }
                            cx.notify();
                        })),
                )
            })
            .children(menu)
            .into_any_element()
    }
}

fn sidebar_avatar(url: impl Into<SharedString>, size: Pixels) -> Div {
    let url: SharedString = url.into();
    div()
        .size(size)
        .flex_none()
        .rounded_full()
        .overflow_hidden()
        .bg(theme::well())
        .when(!url.is_empty(), |d| {
            d.child(crate::images::img(url).size_full().rounded_full().object_fit(gpui::ObjectFit::Cover))
        })
}

pub fn width(collapsed: bool) -> f32 {
    if collapsed { 48. } else { 192. }
}
