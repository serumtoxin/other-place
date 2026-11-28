use gpui::{
    Context, Entity, FontWeight, InteractiveElement, IntoElement, ListAlignment, ListState,
    ParentElement, Render, StatefulInteractiveElement, Styled, Window, div, list, prelude::*, px,
};

use crate::nav::{self, NavRequest};
use crate::player_view::WatchInfo;
use crate::state::AppState;
use crate::theme;
use crate::userdata::HistoryKind;
use crate::widgets::{self, ButtonStyle, button, tabs};

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Watched(HistoryKind),
    Bookmarks,
    Snippets,
}

pub struct HistoryPage {
    app_state: Entity<AppState>,
    tab: Tab,
    menu: Option<(gpui::Point<gpui::Pixels>, crate::userdata::HistoryEntry)>,
    list: ListState,
    rows: Vec<crate::userdata::HistoryEntry>,
    shown: (Tab, Vec<String>),
}

impl HistoryPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let app_state = AppState::global(cx);
        cx.observe(&app_state, |_, _, cx| cx.notify()).detach();
        let tab = Tab::Watched(HistoryKind::Stream);
        Self { app_state, tab, menu: None, list: ListState::new(1, ListAlignment::Top, px(800.)), rows: Vec::new(), shown: (tab, Vec::new()) }
    }
}

impl Render for HistoryPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = match self.tab {
            Tab::Watched(k) => k,
            Tab::Snippets => return self.render_snippets(self.tab_bar(cx), cx).into_any_element(),
            Tab::Bookmarks => return self.render_bookmarks(self.tab_bar(cx), cx).into_any_element(),
        };
        self.sync_list(tab, cx);
        let menu = self.render_menu(cx);
        div()
            .relative()
            .size_full()
            .child(list(self.list.clone(), cx.processor(|this, ix, _window, cx| this.render_item(ix, cx))).size_full())
            .children(menu)
            .into_any_element()
    }
}

impl HistoryPage {
    fn tab_bar(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let state = self.app_state.read(cx);
        let snippet_count = state.history.snippets.len();
        let bookmark_count = state.history.vod_bookmarks.len();
        let this = cx.entity();
        tabs(
            "history-tabs",
            [HistoryKind::Stream, HistoryKind::Vod, HistoryKind::Clip]
                .into_iter()
                .map(|k| (Tab::Watched(k), format!("{} ({})", k.label(), state.history.entries.iter().filter(|e| e.kind == k).count()).into()))
                .chain(std::iter::once((Tab::Bookmarks, format!("Bookmarks ({bookmark_count})").into())))
                .chain(std::iter::once((Tab::Snippets, format!("Snippets ({snippet_count})").into())))
                .collect(),
            self.tab,
            move |t, _, cx| this.update(cx, |p, cx| {
                p.tab = t;
                cx.notify();
            }),
        )
    }

    fn sync_list(&mut self, tab: HistoryKind, cx: &mut Context<Self>) {
        let rows: Vec<_> = self.app_state.read(cx).history.entries.iter().filter(|e| e.kind == tab).cloned().collect();
        let ids: Vec<String> = rows.iter().map(|e| e.id.clone()).collect();
        if self.shown.0 != self.tab {
            self.list.reset(rows.len() + 1);
        } else if self.shown.1 != ids {
            let same = self.shown.1.iter().zip(&ids).take_while(|(a, b)| a == b).count();
            self.list.splice(same + 1..self.shown.1.len() + 1, ids.len() - same);
        }
        self.shown = (self.tab, ids);
        self.rows = rows;
    }

    fn render_item(&mut self, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let column = |el: gpui::AnyElement| div().w_full().flex().justify_center().child(div().w_full().max_w(px(1160.)).px(px(super::cards::side_pad())).child(el));
        let Tab::Watched(tab) = self.tab else { return gpui::Empty.into_any_element() };
        if ix == 0 {
            let clear = button("clear-history", format!("Clear {}", tab.label()), ButtonStyle::Secondary, {
                let app_state = self.app_state.clone();
                move |_, _, cx| app_state.update(cx, |s, cx| s.clear_history(tab, cx))
            });
            let receipt = receipt(&self.app_state.read(cx).history.entries);
            let header = super::cards::greeting("History", "the places you've been.".into(), "every room you sat in, by type")
                .child(div().flex().flex_col().items_end().gap_3().child(receipt).child(clear));
            let empty = self.rows.is_empty();
            return column(
                div()
                    .flex()
                    .flex_col()
                    .gap_10()
                    .pt_10()
                    .pb_10()
                    .child(header)
                    .child(div().flex().child(self.tab_bar(cx)))
                    .when(empty, |d| d.child(widgets::empty_state(format!("No {} watched yet.", tab.label().to_lowercase()))))
                    .into_any_element(),
            )
            .into_any_element();
        }
        let i = ix - 1;
        let Some(e) = self.rows.get(i).cloned() else { return gpui::Empty.into_any_element() };
        let last = i + 1 == self.rows.len();
        let row = self.render_row(i, e, cx);
        column(
            div()
                .when(i == 0, |d| d.border_t_1().border_color(theme::border()))
                .when(last, |d| d.pb_16())
                .child(row)
                .into_any_element(),
        )
        .into_any_element()
    }

    fn render_row(&self, i: usize, e: crate::userdata::HistoryEntry, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let app_state = self.app_state.clone();
        let roomy = super::cards::column_width() >= 560.;
        let thumb_w = if roomy { 128. } else { 96. };
        let ended = e.kind == HistoryKind::Stream
            && e.thumbnail.contains("/previews-ttv/live_user_")
            && chrono::Utc::now().timestamp() - e.watched_at > 6 * 3600;
            let info = WatchInfo {
                kind: e.kind,
                id: e.id.clone(),
                channel_login: e.channel_login.clone(),
                channel_name: e.channel_name.clone(),
                channel_id: None,
                title: e.title.clone(),
                game: e.game.clone(),
                thumbnail: e.thumbnail.clone(),
                start: if e.kind == HistoryKind::Vod { e.position } else { 0.0 },
            };
            let progress = e.duration.filter(|d| *d > 0.0).map(|d| (e.position / d) as f32);
            let (kind, id) = (e.kind, e.id.clone());
            let remove_state = app_state.clone();
            let profile = e.channel_login.clone();
            let menu_entry = e.clone();
            let page = cx.entity();
            div()
                .id(("history", i))
                .on_mouse_down(gpui::MouseButton::Right, move |ev: &gpui::MouseDownEvent, _, cx| {
                    let entry = menu_entry.clone();
                    page.update(cx, |p, cx| {
                        p.menu = Some((ev.position, entry));
                        cx.notify();
                    });
                })
                .flex()
                .items_center()
                .gap_4()
                .py_3()
                .cursor_pointer()
                .border_b_1()
                .border_color(theme::border())
                .hover(|s| s.bg(theme::surface_2()))
                .when(roomy, |d| {
                    d.child(
                        div()
                            .w(px(110.))
                            .flex_none()
                            .font_family(theme::mono_font())
                            .text_size(px(11.))
                            .text_color(theme::text_dim())
                            .child(chrono::DateTime::from_timestamp(e.watched_at, 0).map(|t| t.with_timezone(&chrono::Local).format("%Y.%m.%d").to_string()).unwrap_or_default()),
                    )
                })
                .child(
                    div()
                        .relative()
                        .w(px(thumb_w))
                        .h(px(thumb_w * 9. / 16.))
                        .flex_none()
                        .rounded(theme::radius_thumb())
                        .overflow_hidden()
                        .border_1()
                        .border_color(theme::border())
                        .bg(theme::well())
                        .when(!e.thumbnail.is_empty() && !ended, |d| d.child(widgets::framed_img(e.thumbnail.clone(), theme::radius_thumb(), 1.)))
                .when(ended, |d| {
                    d.flex().items_center().justify_center().child(
                        div().font_family(theme::mono_font()).text_size(px(10.)).text_color(theme::text_dim()).child("off air"),
                    )
                })
                        .when_some(progress, |d, p| {
                            d.child(
                                div()
                                    .absolute()
                                    .bottom_0()
                                    .left_0()
                                    .right_0()
                                    .h(px(3.))
                                    .rounded_b(theme::inner_radius(theme::radius_thumb(), 1.))
                                    .bg(theme::overlay())
                                    .child(div().h_full().w(gpui::relative(p.clamp(0.0, 1.0))).rounded_bl(theme::inner_radius(theme::radius_thumb(), 1.)).bg(theme::accent())),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(if e.title.is_empty() { widgets::fit_name("title", e.channel_name.clone()) } else { widgets::fit_text("title", e.title.clone(), 1) }.text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme::text()))
                        .child(
                            crate::hover::track(div().id(("history-channel", i)), ("history-channel", i).into())
                                .text_sm()
                                .text_color(theme::text_muted())
                                .when(crate::hover::is(&("history-channel", i).into()), |d| d.text_color(theme::link()))
                                .child(widgets::fit_name("channel", e.channel_name.clone()))
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    nav::navigate(cx, NavRequest::Profile(profile.clone()));
                                }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_dim())
                                .child(match (e.kind, e.duration) {
                                    (HistoryKind::Vod, Some(d)) => format!(
                                        "Watched {} · {} / {}",
                                        widgets::relative_from_unix(e.watched_at),
                                        widgets::format_duration(e.position),
                                        widgets::format_duration(d)
                                    ),
                                    _ => format!("Watched {}", widgets::relative_from_unix(e.watched_at)),
                                }),
                        )
                        .when_some(e.watched_until.filter(|_| e.kind == HistoryKind::Vod), |d, until| {
                            let mut resume = info.clone();
                            resume.start = until;
                            let clear_state = app_state.clone();
                            let vod_id = e.id.clone();
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(widgets::icon("check").size_3p5().text_color(theme::ink(theme::success())))
                                    .child(div().text_xs().text_color(theme::ink(theme::success())).child(format!("Watched up to {}", widgets::format_duration(until))))
                                    .child(
                                        div()
                                            .id(("resume-mark", i))
                                            .text_xs()
                                            .text_color(theme::link())
                                            .cursor_pointer()
                                            .hover(|s| s.underline())
                                            .child("Resume there")
                                            .on_click(move |_, _, cx| {
                                                cx.stop_propagation();
                                                nav::navigate(cx, NavRequest::Watch(resume.clone()));
                                            }),
                                    )
                                    .child(
                                        crate::hover::track(div().id(("clear-mark", i)), ("clear-mark", i).into())
                                            .text_xs()
                                            .text_color(theme::text_dim())
                                            .cursor_pointer()
                                            .when(crate::hover::is(&("clear-mark", i).into()), |d| d.text_color(theme::ink(theme::danger())))
                                            .child("Clear")
                                            .on_click(move |_, _, cx| {
                                                cx.stop_propagation();
                                                clear_state.update(cx, |s, cx| s.set_watched_until(&vod_id, None, cx));
                                            }),
                                    ),
                            )
                        }),
                )
                .child(
                    widgets::icon_button(("remove", i), "x", move |_, _, cx| {
                        cx.stop_propagation();
                        remove_state.update(cx, |s, cx| s.remove_history(kind, &id, cx));
                    }),
                )
                .map(|d| nav::middle_click_new_tab(d, info.clone()))
                .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Watch(info.clone())))
    }
}

impl HistoryPage {
    fn render_menu(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (pos, e) = self.menu.clone()?;
        let info = WatchInfo {
            kind: e.kind,
            id: e.id.clone(),
            channel_login: e.channel_login.clone(),
            channel_name: e.channel_name.clone(),
            channel_id: None,
            title: e.title.clone(),
            game: e.game.clone(),
            thumbnail: e.thumbnail.clone(),
            start: 0.0,
        };
        let copy = |url: String| -> Box<dyn Fn(&mut gpui::App)> { Box::new(move |cx: &mut gpui::App| cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()))) };
        let watch = |start: f64| -> Box<dyn Fn(&mut gpui::App)> {
            let mut i = info.clone();
            i.start = start;
            Box::new(move |cx: &mut gpui::App| nav::navigate(cx, NavRequest::Watch(i.clone())))
        };
        let login = e.channel_login.clone();
        let hms = |t: f64| {
            let t = t as u64;
            format!("{}h{}m{}s", t / 3600, t / 60 % 60, t % 60)
        };
        let mut items: Vec<(&'static str, String, Box<dyn Fn(&mut gpui::App)>)> = Vec::new();
        match e.kind {
            HistoryKind::Stream => {
                items.push(("play", "Watch".into(), watch(0.0)));
                let l = login.clone();
                items.push(("grid", "Add to multistream".into(), Box::new(move |cx| nav::navigate(cx, NavRequest::AddStream(l.clone())))));
                items.push(("external", "Copy channel link".into(), copy(format!("https://www.twitch.tv/{login}"))));
            }
            HistoryKind::Vod => {
                if e.position > 5.0 {
                    items.push(("play", format!("Resume at {}", widgets::format_duration(e.position)), watch(e.position)));
                }
                items.push(("refresh", "Play from the start".into(), watch(0.0)));
                if let Some(u) = e.watched_until {
                    items.push(("check", format!("Resume from watched-up-to ({})", widgets::format_duration(u)), watch(u)));
                    let (app, id) = (self.app_state.clone(), e.id.clone());
                    items.push(("x", "Clear watched-up-to mark".into(), Box::new(move |cx| app.update(cx, |s, cx| s.set_watched_until(&id, None, cx)))));
                }
                items.push(("external", "Copy link at this point".into(), copy(format!("https://www.twitch.tv/videos/{}?t={}", e.id, hms(e.position)))));
            }
            HistoryKind::Clip => {
                items.push(("play", "Play clip".into(), watch(0.0)));
                items.push(("external", "Copy clip link".into(), copy(format!("https://clips.twitch.tv/{}", e.id))));
            }
        }
        let mut in_tab = info.clone();
        in_tab.start = if e.kind == HistoryKind::Vod && e.position > 5.0 { e.position } else { 0.0 };
        items.insert(1, ("plus", "Open in new tab".into(), Box::new(move |cx| nav::navigate(cx, NavRequest::WatchInNewTab(in_tab.clone())))));
        let l = login.clone();
        items.push(("user", format!("Open {}'s channel", e.channel_name), Box::new(move |cx| nav::navigate(cx, NavRequest::Profile(l.clone())))));
        let (app, kind, id) = (self.app_state.clone(), e.kind, e.id.clone());
        items.push(("trash", "Remove from history".into(), Box::new(move |cx| app.update(cx, |s, cx| s.remove_history(kind, &id, cx)))));
        let items: Vec<(&'static str, String, std::rc::Rc<dyn Fn(&mut gpui::App)>)> = items.into_iter().map(|(i, l, f)| (i, l, std::rc::Rc::from(f))).collect();
        Some(
            gpui::deferred(
                gpui::anchored().position(pos).snap_to_window_with_margin(px(8.)).child(
                    div()
                        .id("history-menu")
                        .occlude()
                        .min_w(px(220.))
                        .py_1()
                        .rounded(theme::radius_sm())
                        .bg(theme::surface_2())
                        .border(px(theme::border_w()))
                        .border_color(theme::border())
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            cx.notify();
                        }))
                        .children(items.into_iter().enumerate().map(|(i, (icon_name, label, action))| {
                            let id = gpui::ElementId::from(("history-menu-item", i));
                            let hovered = crate::hover::is(&id);
                            crate::hover::track(div().id(id.clone()), id)
                                .flex()
                                .items_center()
                                .gap_2()
                                .px_3()
                                .py_1p5()
                                .text_sm()
                                .text_color(theme::text())
                                .cursor_pointer()
                                .rounded(theme::radius_sm())
                                .when(hovered, |d| d.bg(theme::accent()).text_color(theme::on_accent()))
                                .child(widgets::icon(icon_name).size_3p5().text_color(if hovered { theme::on_accent() } else { theme::text_muted() }))
                                .child(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.menu = None;
                                    action(cx);
                                    cx.notify();
                                }))
                        })),
                ),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    fn render_bookmarks(&self, tab_bar: gpui::Stateful<gpui::Div>, cx: &mut Context<Self>) -> impl IntoElement {
        let bookmarks = self.app_state.read(cx).history.vod_bookmarks.clone();
        let bookmark_w = if super::cards::column_width() >= 560. { 144. } else { 104. };
        let list = if bookmarks.is_empty() {
            widgets::empty_state("No bookmarks yet. While watching a VOD, click the ☆ in the controls to save the moment with a note.").into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(bookmarks.into_iter().enumerate().map(|(i, b)| {
                    let app_state = self.app_state.clone();
                    let info = WatchInfo {
                        kind: HistoryKind::Vod,
                        id: b.vod_id.clone(),
                        channel_login: b.channel_login.clone(),
                        channel_name: b.channel_name.clone(),
                        channel_id: None,
                        title: b.title.clone(),
                        game: String::new(),
                        thumbnail: b.thumbnail.clone(),
                        start: b.time,
                    };
                    let url = b.url();
                    let id = b.id;
                    widgets::panel()
                        .id(("vod-bookmark", i))
                        .flex()
                        .items_center()
                        .gap_4()
                        .p_2()
                        .cursor_pointer()
                        .hover(|s| s.border_color(theme::accent()))
                        .child(
                            div()
                                .relative()
                                .w(px(bookmark_w))
                                .h(px(bookmark_w * 9. / 16.))
                                .flex_none()
                                .rounded(theme::radius_thumb())
                                .overflow_hidden()
                                .border_1()
                                .border_color(theme::border())
                                .bg(theme::well())
                                .when(!b.thumbnail.is_empty(), |d| d.child(widgets::framed_img(b.thumbnail.clone(), theme::radius_thumb(), 1.)))
                                .child(div().absolute().bottom_1().right_1().child(widgets::lcd(widgets::format_duration(b.time)))),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(widgets::fit_text("title", if b.title.is_empty() { format!("VOD {}", b.vod_id) } else { b.title.clone() }, 1).text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme::text()))
                                .child(widgets::fit_text_as("saved", format!("{} · saved {}", widgets::shorten_name(&b.channel_name), widgets::relative_from_unix(b.created_at)), format!("{} · saved {}", b.channel_name, widgets::relative_from_unix(b.created_at))).text_xs().text_color(theme::text_muted()))
                                .when(!b.note.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .px_2()
                                            .py_1()
                                            .rounded(theme::radius_sm())
                                            .bg(theme::surface_2())
                                            .border_l(px(3.))
                                            .border_color(theme::marker())
                                            .text_sm()
                                            .text_color(theme::text())
                                            .child(b.note.clone()),
                                    )
                                }),
                        )
                        .child(
                            widgets::icon_button(("copy-bookmark-link", i), "external", move |_, _, cx| {
                                cx.stop_propagation();
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(url.clone()));
                            })
                            .tooltip(|_, cx| widgets::Tooltip::view("Copy link with timestamp", cx)),
                        )
                        .child(widgets::icon_button(("remove-vod-bookmark", i), "x", move |_, _, cx| {
                            cx.stop_propagation();
                            app_state.update(cx, |s, cx| s.remove_vod_bookmark(id, cx));
                        }))
                        .map(|d| nav::middle_click_new_tab(d, info.clone()))
                        .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Watch(info.clone())))
                }))
                .into_any_element()
        };
        let header = super::cards::header("History", "Everything you've watched, by type");
        super::cards::page("history-page", super::cards::content().child(header).child(div().flex().child(tab_bar)).child(list))
    }

    fn render_snippets(&self, tab_bar: gpui::Stateful<gpui::Div>, cx: &mut Context<Self>) -> impl IntoElement {
        let snippets = self.app_state.read(cx).history.snippets.clone();
        let list = if snippets.is_empty() {
            widgets::empty_state("No snippets yet. Right-click a chat message and choose Save as snippet.").into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(snippets.into_iter().enumerate().map(|(i, b)| {
                    let app_state = self.app_state.clone();
                    let id = b.id.clone();
                    let channel = b.channel.clone();
                    let copy = format!("{}: {}", b.display_name, b.text);
                    let sent = chrono::DateTime::from_timestamp_millis(b.sent_at_ms)
                        .map(|t| t.with_timezone(&chrono::Local).format("%b %-d %Y, %H:%M").to_string())
                        .unwrap_or_default();
                    widgets::panel()
                        .id(("snippet", i))
                        .flex()
                        .items_start()
                        .gap_3()
                        .p_3()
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
                                        .flex_wrap()
                                        .items_center()
                                        .gap_x_2()
                                        .child(
                                            div()
                                                .font_weight(FontWeight::BOLD)
                                                .text_sm()
                                                .text_color(theme::username_color(b.color.as_deref(), &b.login))
                                                .child(b.display_name.clone()),
                                        )
                                        .child(
                                            crate::hover::track(div().id(("snippet-channel", i)), ("snippet-channel", i).into())
                                                .text_xs()
                                                .text_color(theme::text_muted())
                                                .cursor_pointer()
                                                .when(crate::hover::is(&("snippet-channel", i).into()), |d| d.text_color(theme::link()))
                                                .child(widgets::fit_text_as("snippet-in", format!("in #{}", widgets::shorten_name(&b.channel)), format!("in #{}", b.channel)))
                                                .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Profile(channel.clone()))),
                                        )
                                        .child(div().text_xs().text_color(theme::text_dim()).child(sent)),
                                )
                                .child(div().text_sm().text_color(theme::text()).child(b.text.clone())),
                        )
                        .child(widgets::icon_button(("copy-snippet", i), "note", move |_, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
                        }))
                        .child(widgets::icon_button(("remove-snippet", i), "x", move |_, _, cx| {
                            app_state.update(cx, |s, cx| s.remove_snippet(&id, cx));
                        }))
                }))
                .into_any_element()
        };
        let header = super::cards::header("History", "Everything you've watched, by type");
        super::cards::page("history-page", super::cards::content().child(header).child(div().flex().child(tab_bar)).child(list))
    }
}

fn receipt(entries: &[crate::userdata::HistoryEntry]) -> gpui::Div {
    let now = chrono::Utc::now().timestamp();
    let week: Vec<_> = entries.iter().filter(|e| now - e.watched_at < 7 * 86_400).collect();
    let count = |k: HistoryKind| week.iter().filter(|e| e.kind == k).count();
    let mut games: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for e in &week {
        if !e.game.is_empty() {
            *games.entry(e.game.as_str()).or_default() += 1;
        }
    }
    let mostly = games.into_iter().max_by_key(|(g, n)| (*n, std::cmp::Reverse(*g))).map(|(g, _)| g.to_lowercase()).unwrap_or_else(|| "—".into());
    let last = week.iter().max_by_key(|e| e.watched_at).map(|e| e.channel_login.clone()).unwrap_or_else(|| "—".into());
    let mut rooms: std::collections::HashMap<&str, (usize, i64)> = std::collections::HashMap::new();
    for e in &week {
        let r = rooms.entry(e.channel_login.as_str()).or_default();
        r.0 += 1;
        r.1 = r.1.max(e.watched_at);
    }
    let usual = rooms.into_iter().max_by_key(|(_, v)| *v).map(|(c, _)| c.to_string()).unwrap_or_else(|| "—".into());
    let mono = |size: f32| div().font_family(theme::mono_font()).text_size(px(size));
    let line = |label: &str, value: String| {
        div()
            .flex()
            .items_end()
            .gap_1()
            .child(mono(11.).text_color(theme::text_muted()).child(label.to_string()))
            .child(mono(11.).flex_1().min_w(px(12.)).overflow_hidden().whitespace_nowrap().text_color(theme::text_dim()).child(".".repeat(60)))
            .child(mono(11.).max_w(px(150.)).overflow_hidden().whitespace_nowrap().text_color(theme::text()).child(value))
    };
    div()
        .w(px(super::cards::fit_column(250.)))
        .flex()
        .flex_col()
        .gap_1p5()
        .p_4()
        .bg(theme::surface_2())
        .border_1()
        .border_color(theme::border())
        .child(
            div()
                .flex()
                .justify_between()
                .pb_2()
                .child(mono(10.).text_color(theme::text_dim()).child("RECEIPT · 7 DAYS"))
                .child(mono(10.).text_color(theme::text_dim()).child(format!("NO. {:04}", entries.len()))),
        )
        .child(line("live", count(HistoryKind::Stream).to_string()))
        .child(line("vods", count(HistoryKind::Vod).to_string()))
        .child(line("clips", count(HistoryKind::Clip).to_string()))
        .child(line("usual", usual))
        .child(line("mostly", mostly))
        .child(line("last", last))
        .child(mono(11.).mt_1().overflow_hidden().whitespace_nowrap().text_color(theme::text_dim()).child("-".repeat(60)))
        .child(
            div()
                .flex()
                .justify_between()
                .pt_1()
                .child(mono(11.).text_color(theme::text()).child("total visits"))
                .child(mono(11.).text_color(theme::accent_ink()).child(week.len().to_string())),
        )
        .child(mono(10.).pt_1().text_color(theme::text_dim()).child("come back anytime."))
}
