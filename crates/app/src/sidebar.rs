use gpui::{
    Context, Div, Entity, FocusHandle, Hsla, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Pixels, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div,
    linear_color_stop, linear_gradient, prelude::*, px,
};

use crate::chat::dock::ChatDock;
use crate::frog;
use crate::nav::{self, NavRequest};
use crate::pages::cards::{self, StreamerMenu};
use crate::player_view::WatchInfo;
use crate::state::{AppState, FeedTrouble};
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
    scroll: ScrollHandle,
    row_focus: Vec<FocusHandle>,
    fold_focus: FocusHandle,
}

impl Sidebar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let app_state = AppState::global(cx);
        cx.observe(&app_state, |_, _, cx| cx.notify()).detach();
        let dock = ChatDock::global(cx);
        cx.observe(&dock, |_, _, cx| cx.notify()).detach();
        Self {
            app_state,
            menu: None,
            active: ActivePage::Browse,
            force_collapsed: false,
            squeezed: false,
            scroll: ScrollHandle::new(),
            row_focus: Vec::new(),
            fold_focus: cx.focus_handle().tab_stop(true),
        }
    }
}

impl Sidebar {
    pub fn reveal_focus(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !window.last_input_was_keyboard() {
            return;
        }
        if let Some(i) = self.row_focus.iter().position(|f| f.is_focused(window)) {
            self.scroll.scroll_to_item(i);
            cx.notify();
        }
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

struct Notice {
    title: &'static str,
    body: String,
}

impl Notice {
    fn new(title: &'static str, body: impl Into<String>) -> Self {
        Self { title, body: body.into() }
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_dock(window, cx)
    }
}

impl Sidebar {
    fn render_dock(&mut self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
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
        let notice = if rows.is_empty() {
            if logged_in {
                match &state.feed_trouble {
                    Some(FeedTrouble::Renewing) => Some(Notice::new("renewing", "checking your twitch login…")),
                    Some(FeedTrouble::Waiting { reason, .. }) | Some(FeedTrouble::Retrying { reason }) => {
                        Some(Notice::new("offline", reason.clone()))
                    }
                    None if state.follows_loading => Some(Notice::new("checking", "finding who's live right now…")),
                    None if state.follows.is_empty() => {
                        Some(Notice::new("all quiet", "follow channels and the ones that go live will show up here."))
                    }
                    None => Some(Notice::new("all quiet", "none of the channels you follow are live right now.")),
                }
            } else if state.popular_error {
                Some(Notice::new("offline", "couldn't reach twitch. live channels will show up when the connection is back."))
            } else if state.popular_loading {
                Some(Notice::new("tuning in", "looking for live channels…"))
            } else {
                Some(Notice::new("all quiet", "no live channels to show right now."))
            }
        } else {
            None
        };
        self.live_index(window, rows, collapsed, if logged_in { "Following" } else { "Live" }, notice, cx)
    }

    fn live_index(
        &mut self,
        window: &Window,
        rows: Vec<LiveRow>,
        collapsed: bool,
        title: &'static str,
        notice: Option<Notice>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let count = rows.len();
        let has_rows = !rows.is_empty();
        let app_state = self.app_state.clone();
        let this = cx.entity();
        let quiet = theme::readable_on(theme::text_muted(), theme::bg(), 5.3);
        let moss = theme::readable_on(theme::accent(), theme::bg(), 5.0);
        let watching = ChatDock::try_global(cx).and_then(|d| d.read(cx).watching_channel());
        while self.row_focus.len() < count {
            self.row_focus.push(cx.focus_handle().tab_stop(true));
        }
        let row_focus = self.row_focus.clone();
        let fold_focus = self.fold_focus.clone();
        let scroll = self.scroll.clone();
        let scrolled = scroll.offset().y < px(-0.5);
        let fold_focused = fold_focus.is_focused(window) && window.last_input_was_keyboard();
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
        let count_label = widgets::mono(10.5).text_color(quiet).child(format!("{count:02}"));
        let list = div()
            .id("live-list")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
            .flex()
            .flex_col()
            .pt(px(2.))
            .when(has_rows, |d| d.pb(px(24.)))
            .when_some(notice, |d, notice| d.child(empty_notice(notice, collapsed, quiet)))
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
                let focus = row_focus.get(i).cloned();
                let focused = focus.as_ref().is_some_and(|f| f.is_focused(window) && window.last_input_was_keyboard());
                let played = watching.as_deref().is_some_and(|w| w.eq_ignore_ascii_case(&r.login));
                let name_color = if played || focused { moss } else { theme::text() };
                div()
                    .id(("live", i))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .flex_none()
                    .when_some(focus.clone(), |d, f| d.track_focus(&f))
                    .when_some(focus, |d, _| d.focus_visible(|s| s.bg(theme::accent_soft())))
                    .hover(|st| st.bg(theme::hover()))
                    .when(collapsed, |d| d.justify_center().size(px(40.)).mx(px(4.)).rounded_full())
                    .when(!collapsed, |d| d.h(px(52.)).mx(px(6.)).px(px(6.)).gap(px(10.)).rounded(px(6.)))
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .child(sidebar_avatar(r.avatar.clone(), px(30.)))
                            .when(played, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .bottom(px(-1.))
                                        .right(px(-1.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(10.))
                                        .rounded_full()
                                        .bg(theme::bg())
                                        .child(div().size(px(6.)).rounded_full().bg(theme::accent())),
                                )
                            }),
                    )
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
                                        .text_color(name_color),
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
                    .map(|d| frog::source(d, &info, frog::Lift::Face { left: 6., size: 30., avatar: r.avatar }))
                    .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Watch(info.clone())))
            }));
        let top_fade = div()
            .absolute()
            .left_0()
            .right_0()
            .top_0()
            .h(px(24.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(theme::bg(), 0.),
                linear_color_stop(theme::bg().opacity(0.), 1.),
            ));
        let bottom_fade = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(px(24.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(theme::bg().opacity(0.), 0.),
                linear_color_stop(theme::bg(), 1.),
            ));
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
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .when(has_rows, |d| d.child(bottom_fade))
                    .when(has_rows && scrolled, |d| d.child(top_fade)),
            )
            .when(!self.squeezed, |d| {
                d.child(
                    widgets::mono(10.5)
                        .id("collapse")
                        .flex()
                        .items_center()
                        .h(px(34.))
                        .mx(px(6.))
                        .px(px(6.))
                        .cursor_pointer()
                        .track_focus(&fold_focus)
                        .focus_visible(|s| s.bg(theme::accent_soft()))
                        .text_color(if fold_focused { theme::text() } else { quiet })
                        .hover(|s| s.text_color(theme::text()))
                        .when(collapsed, |d| d.justify_center().mx(px(4.)).px_0().rounded_full())
                        .when(!collapsed, |d| d.rounded(px(6.)))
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

fn empty_notice(notice: Notice, collapsed: bool, quiet: Hsla) -> Div {
    if collapsed {
        let label = match notice.title {
            "all quiet" => "quiet",
            "tuning in" => "tuning",
            other => other,
        };
        let title = SharedString::from(notice.title);
        let body = SharedString::from(notice.body);
        div().flex().justify_center().pt(px(14.)).px(px(2.)).child(
            widgets::mono(9.)
                .id("sidebar-empty")
                .line_height(px(12.))
                .text_center()
                .text_color(quiet)
                .child(label)
                .tooltip(move |_, cx| Tooltip::with_subtitle(title.clone(), body.clone(), cx)),
        )
    } else {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.))
            .pt(px(26.))
            .px(px(10.))
            .child(widgets::display_text(notice.title, 12.).text_color(theme::text()).text_center())
            .child(widgets::mono(10.5).line_height(px(16.)).text_color(quiet).text_center().child(notice.body))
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
