use gpui::{
    AnyElement, App, Context, Div, ElementId, Focusable, InteractiveElement,
    IntoElement, ParentElement, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::*, px,
};

use super::{AddTo, MAX_STREAMS, WatchPage};
use crate::nav::{self, NavRequest};
use crate::player_view::WatchInfo;
use crate::search::SearchStatus;
use crate::settings::MultistreamLayout;
use crate::state::AppState;
use crate::theme;
use crate::userdata::HistoryKind;
use crate::widgets::channel_search;
use crate::widgets::input::{InputEvent, TextInput, text_field};
use crate::widgets::{self, Popover, Tooltip};

impl WatchPage {
    pub(super) fn toggle_add(&mut self, to: AddTo, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.adding.take().map(|(_, _, t)| t);
        if was == Some(to) || crate::clicks::just_dismissed(add_key(to)) {
            self.add_search.clear();
            cx.notify();
            return;
        }
        let input = cx.new(|cx| TextInput::new("Channel name", cx));
        self.add_search.clear();
        let sub = cx.subscribe_in(&input, window, move |this: &mut WatchPage, input, ev: &InputEvent, window, cx| match ev {
            InputEvent::Changed => {
                let query = input.read(cx).text().to_string();
                this.add_search.query(&query, cx, |this, outcome| this.add_search.finish(outcome));
                cx.notify();
            }
            InputEvent::Down => {
                if this.add_search.next() {
                    cx.notify();
                }
            }
            InputEvent::Up => {
                if this.add_search.prev() {
                    cx.notify();
                }
            }
            InputEvent::Submit => {
                let text = input.read(cx).text().to_string();
                let login = this.add_search.pick(&text).unwrap_or_default();
                this.adding = None;
                this.add_search.clear();
                if !login.is_empty() {
                    this.add_to(to, &login, window, cx);
                } else {
                    cx.notify();
                }
            }
            InputEvent::Escape => {
                this.adding = None;
                this.add_search.clear();
                cx.notify();
            }
            _ => {}
        });
        let fh = input.focus_handle(cx);
        window.focus(&fh, cx);
        self.adding = Some((input, sub, to));
        cx.notify();
    }

    fn add_to(&mut self, to: AddTo, login: &str, window: &mut Window, cx: &mut Context<Self>) {
        match to {
            AddTo::Grid => self.add_stream(login, window, cx),
            AddTo::NewTab => {
                let login = login.trim().trim_start_matches('#').to_lowercase();
                if !login.is_empty() {
                    self.open_in_new_tab(WatchInfo::live(&login), window, cx);
                }
            }
        }
    }

    pub(super) fn render_info_bar(
        &self,
        combined: bool,
        vertical: bool,
        info_grid_popover: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let active = &self.slots[self.active];
        let info = active.player.read(cx).info().cloned()?;
        if self.fullscreen || self.theater {
            return None;
        }
        let can_add = self.slots.len() < MAX_STREAMS;
        let multi = self.slots.len() > 1;
        let very_narrow = !crate::pages::cards::page_at_least(360.);
        let avatar = active.channel.as_ref().map(|u| u.avatar.clone()).unwrap_or_default();
        let followers = active.channel.as_ref().map(|u| u.followers);
        let partner = active.channel.as_ref().is_some_and(|u| u.partner);
        let login = info.channel_login.clone();
        let following = {
            let id = active.channel.as_ref().map(|u| u.id.as_str()).or(info.channel_id.as_deref());
            AppState::global(cx)
                .read(cx)
                .follows
                .iter()
                .any(|f| Some(f.broadcaster_id.as_str()) == id || f.broadcaster_login.eq_ignore_ascii_case(&login))
        };
        let stream = active.stream.clone();
        let is_live = info.kind == HistoryKind::Stream;
        let game = stream.as_ref().map(|s| s.game.clone()).unwrap_or_else(|| info.game.clone());
        let tags = stream.as_ref().map(|s| s.tags.clone()).unwrap_or_default();
        let viewers = stream.as_ref().map(|s| s.viewers);
        let kind_label = match info.kind {
            HistoryKind::Stream => None,
            HistoryKind::Vod => Some("Past broadcast"),
            HistoryKind::Clip => Some("Clip"),
        };
        let quiet = quiet_ink();

        let mut actions: Vec<AnyElement> = Vec::new();
        actions.push(
            div()
                .relative()
                .child(
                    bar_icon_button("add-stream", "grid", false, cx.listener(|this, _, window, cx| this.toggle_add(AddTo::Grid, window, cx)))
                        .when(!can_add, |b| b.opacity(0.4))
                        .tooltip(move |_, cx| {
                            Tooltip::view(if can_add { "Add another stream to this tab" } else { "Up to 6 streams per tab" }, cx)
                        }),
                )
                .children(info_grid_popover)
                .into_any_element(),
        );
        if multi {
            let (icon_name, tip) = match self.split.flipped() {
                MultistreamLayout::Stacked => ("rows", "Stack the streams: one above the other"),
                MultistreamLayout::SideBySide => ("columns", "Put the streams side by side"),
            };
            if !self.spotlight {
                actions.push(
                    bar_icon_button("split-tiles", icon_name, false, cx.listener(|this, _, _, cx| this.toggle_split(cx)))
                        .tooltip(move |_, cx| Tooltip::view(tip, cx))
                        .into_any_element(),
                );
            }
            actions.push(
                bar_icon_button(
                    "combine-chats",
                    "message",
                    combined,
                    cx.listener(|this, _, _, cx| this.toggle_combined_chat(cx)),
                )
                .tooltip(move |_, cx| {
                    Tooltip::view(
                        if combined {
                            "Chats combined: click for only the chat of the stream you hear"
                        } else {
                            "Combine these streams' chats into one"
                        },
                        cx,
                    )
                })
                .into_any_element(),
            );
        }
        let vertical_tip = vertical;
        actions.push(
            bar_icon_button("toggle-vertical", "layout-bottom", vertical, |_, _, cx| nav::navigate(cx, NavRequest::ToggleVertical))
                .tooltip(move |_, cx| {
                    Tooltip::view(
                        if vertical_tip {
                            "Side-by-side layout: put chat beside the video (V)"
                        } else {
                            "Vertical layout: put chat below the video (V)"
                        },
                        cx,
                    )
                })
                .into_any_element(),
        );
        let bell_login = login.to_lowercase();
        let bell_on = AppState::global(cx).read(cx).settings.notifications.channels.get(&bell_login).is_some_and(|c| c.live || c.game_changes);
        let bell_name = info.channel_name.clone();
        let bell_tip = if bell_on { "Notifications on (click to change)" } else { "Get notified when they go live" };
        actions.push(
            bar_icon_button("watch-bell", "bell", bell_on, move |e: &gpui::ClickEvent, _, cx| {
                let pos = e.position();
                let (login, name) = (bell_login.clone(), bell_name.clone());
                crate::notify::Notifier::global(cx).update(cx, |n, cx| n.open_popover(&login, &name, pos, cx));
            })
            .tooltip(move |_, cx| Tooltip::view(bell_tip, cx))
            .into_any_element(),
        );
        let about_open = self.about_open;
        actions.push(
            bar_icon_button("about-toggle", "info", about_open, cx.listener(|this, _, _, cx| {
                this.about_open = !this.about_open;
                cx.notify();
            }))
            .tooltip(move |_, cx| Tooltip::view(if about_open { "Hide about" } else { "About this channel" }, cx))
            .into_any_element(),
        );

        let profile_login = login.clone();
        let name = div()
            .id("watch-name")
            .min_w(px(0.))
            .cursor_pointer()
            .child(
                widgets::display_name(&info.channel_name, if very_narrow { 13. } else { 14. })
                    .line_height(px(if very_narrow { 20. } else { 21. }))
                    .text_color(theme::text()),
            )
            .hover(|s| s.opacity(0.8))
            .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Profile(profile_login.clone())));
        let mut name_group = div()
            .flex()
            .flex_wrap()
            .items_center()
            .min_w(px(0.))
            .gap_x_2()
            .when(very_narrow, |d| d.gap_x_1p5())
            .gap_y_0p5()
            .child(name)
            .when(partner, |d| {
                d.child(
                    widgets::verified(if very_narrow { 12. } else { 14. })
                        .id("watch-partner")
                        .tooltip(|_, cx| Tooltip::view("Twitch partner", cx)),
                )
            })
            .when(following, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .text_color(theme::readable_on(theme::accent(), theme::surface(), 4.5))
                        .child(widgets::icon("heart-filled").size(px(11.)))
                        .child(widgets::mono(10.5).child("following")),
                )
            });
        if let Some(k) = kind_label {
            name_group = name_group.child(widgets::mono(10.5).flex_none().text_color(quiet).child(k.to_lowercase()));
        }
        let head = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_x_2()
            .gap_y_1()
            .min_w_0()
            .child(name_group)
            .when_some(stats_line(viewers, followers, quiet, very_narrow), |d, s| d.child(s));

        let has_meta = !game.is_empty() || !tags.is_empty();
        let mut meta = div().flex().items_center().flex_wrap().gap_x_3().gap_y_1().min_w_0().line_height(px(15.));
        if !game.is_empty() {
            let target = game.clone();
            meta = meta.child(
                div()
                    .id("watch-game")
                    .min_w(px(0.))
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.8))
                    .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Category(target.clone())))
                    .child(
                        widgets::fit_text("watch-game", game.clone(), 1)
                            .min_w(px(0.))
                            .font_family(theme::mono_font())
                            .text_size(px(11.5))
                            .text_color(theme::link()),
                    ),
            );
        }
        for tag in &tags {
            meta = meta.child(
                widgets::fit_text("watch-tag", tag.to_lowercase(), 1)
                    .min_w(px(0.))
                    .font_family(theme::mono_font())
                    .text_size(px(11.5))
                    .text_color(quiet),
            );
        }

        let title = info.title.clone();
        let main = div()
            .flex()
            .flex_col()
            .flex_1()
            .when(very_narrow, |d| d.min_w(px(0.)).overflow_hidden())
            .when(!very_narrow, |d| d.min_w(px(240.)))
            .gap_0p5()
            .child(head)
            .when(!title.is_empty(), |d| {
                d.child(widgets::fit_text("title", title, 2).text_sm().line_height(px(17.)).text_color(theme::text()))
            })
            .when(has_meta, |d| d.child(meta));

        let avatar_login = login.clone();
        let avatar_el = div()
            .id("watch-avatar")
            .flex_none()
            .cursor_pointer()
            .child(widgets::live_avatar(avatar, px(if very_narrow { 32. } else if vertical { 40. } else { 52. }), is_live && stream.is_some()))
            .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Profile(avatar_login.clone())));

        if very_narrow {
            return Some(
                div()
                    .flex()
                    .flex_none()
                    .flex_col()
                    .gap_2()
                    .px_2()
                    .py_2()
                    .bg(theme::surface())
                    .child(div().flex().items_start().gap_2().min_w_0().child(avatar_el).child(main))
                    .child(div().flex().flex_wrap().items_center().gap_1().children(actions))
                    .into_any_element(),
            );
        }
        Some(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap_x_3()
                .gap_y_2()
                .px_4()
                .when(vertical, |d| d.py_2())
                .when(!vertical, |d| d.py_2p5())
                .bg(theme::surface())
                .child(avatar_el)
                .child(main)
                .child(div().flex().flex_wrap().items_center().gap_1().children(actions))
                .into_any_element(),
        )
    }

    pub(super) fn render_about(&self) -> Option<AnyElement> {
        if !self.about_open {
            return None;
        }
        let active = &self.slots[self.active];
        let bio = match &active.channel {
            None => "Loading…".to_string(),
            Some(c) if c.description.trim().is_empty() => "No bio.".to_string(),
            Some(c) => c.description.trim().to_string(),
        };
        let quiet = quiet_ink();
        Some(
            div()
                .id("watch-about")
                .flex()
                .flex_col()
                .gap_2()
                .px_4()
                .pb_4()
                .pt_1()
                .flex_none()
                .max_h(px(240.))
                .overflow_y_scroll()
                .bg(theme::surface())
                .child(widgets::mono(10.5).text_color(quiet).child("ABOUT"))
                .child(div().max_w(px(760.)).text_sm().text_color(theme::text()).child(bio))
                .when(!active.links.is_empty(), |d| {
                    d.child(
                        div().flex().flex_wrap().gap_x_5().gap_y_2().children(active.links.iter().enumerate().map(|(i, l)| {
                            let url = l.url.clone();
                            let id: ElementId = ("watch-link", i).into();
                            let hovered = crate::hover::is(&id);
                            crate::hover::track(div().id(id), ("watch-link", i).into())
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .cursor_pointer()
                                .child(widgets::icon("external").size(px(12.)).text_color(if hovered { theme::link() } else { quiet }))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .child(widgets::mono(11.5).text_color(if hovered { theme::link() } else { theme::text() }).child(l.title.clone()))
                                        .child(widgets::mono(10.).text_color(quiet).child(short_url(&l.url))),
                                )
                                .on_click(move |_, _, cx| cx.open_url(&url))
                                .into_any_element()
                        })),
                    )
                })
                .into_any_element(),
        )
    }

    pub(super) fn render_add_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<(AddTo, AnyElement)> {
        let (input, _, to) = self.adding.as_ref()?;
        let (input, to) = (input.clone(), *to);
        let typed = input.read(cx).text().to_string();
        let searching = !typed.trim().is_empty();
        let state = self.app_state.read(cx);
        let watching: Vec<String> = self
            .slots
            .iter()
            .filter_map(|s| s.player.read(cx).info().map(|i| i.channel_login.to_lowercase()))
            .collect();
        let mut picks: Vec<(String, String, String, u64)> = if searching {
            Vec::new()
        } else if state.live.is_empty() {
            state.popular.iter().map(|s| (s.login.clone(), s.display_name.clone(), s.avatar.clone(), s.viewers)).collect()
        } else {
            state
                .live
                .iter()
                .map(|s| {
                    let avatar = state.users.get(&s.user_id).map(|u| u.profile_image_url.clone()).unwrap_or_default();
                    (s.user_login.clone(), s.user_name.clone(), avatar, s.viewer_count)
                })
                .collect()
        };
        picks.retain(|p| !watching.contains(&p.0.to_lowercase()));
        picks.sort_by_key(|p| std::cmp::Reverse(p.3));
        picks.truncate(8);
        let floating = self.fullscreen || self.theater;
        let below = to == AddTo::NewTab || floating;
        let corner = if below { gpui::Anchor::TopRight } else { gpui::Anchor::BottomRight };
        let results = if searching { self.add_search.results().to_vec() } else { Vec::new() };
        let selected = self.add_search.selected();
        let status = self.add_search.status();
        let notice = if searching { self.add_search.notice("Press Enter to open what you typed.") } else { None };
        let retry_input = input.clone();
        let retry = cx.listener(move |this, _, _, cx| {
            let query = retry_input.read(cx).text().to_string();
            this.add_search.query(&query, cx, |this, outcome| this.add_search.finish(outcome));
            cx.notify();
        });
        let title = match to {
            AddTo::Grid => "Add a stream",
            AddTo::NewTab => "Open in a new tab",
        };
        let hint = if searching {
            "Pick a result, or press Enter to open the channel you typed."
        } else {
            match to {
                AddTo::Grid => "Pick a live channel below, or type to search Twitch. Click a stream to hear it.",
                AddTo::NewTab => "Pick a live channel below, or type to search Twitch.",
            }
        };
        let pick = cx.listener(move |this, i: &usize, window, cx| {
            if let Some(login) = this.add_search.login_at(*i) {
                this.adding = None;
                this.add_search.clear();
                this.add_to(to, &login, window, cx);
            }
        });
        let content = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(widgets::section_title(title))
            .child(text_field(&input, window, cx).h(px(32.)).px_3())
            .child(div().text_xs().text_color(theme::text_dim()).child(hint))
            .when_some(notice, |d, text| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap_2()
                        .child(div().text_xs().text_color(theme::text_dim()).child(text))
                        .when(status == SearchStatus::Failed, |d| {
                            d.child(widgets::button("watch-add-search-retry", "try again", widgets::ButtonStyle::Secondary, retry))
                        }),
                )
            })
            .children(channel_search::result_rows(&results, selected, "add-search-result", pick))
            .children(picks.into_iter().enumerate().map(|(i, (login, name, avatar, viewers))| {
                div()
                    .id(("add-pick", i))
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_1()
                    .rounded(theme::radius_sm())
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::hover()))
                    .child(widgets::avatar(avatar, px(24.)))
                    .child(widgets::fit_name("pick-name", name).flex_1().min_w_0().text_sm().text_color(theme::text()))
                    .child(
                        widgets::mono(11.)
                            .text_color(theme::readable_on(theme::live(), theme::surface_2(), 4.5))
                            .child(widgets::format_count(viewers)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.adding = None;
                        this.add_search.clear();
                        this.add_to(to, &login, window, cx);
                    }))
            }));
        let mut pop = Popover::new("add-stream-popover", content)
            .anchor(corner)
            .priority(theme::z::MENU)
            .deferred(!floating)
            .width(px(300.))
            .dismiss_key(add_key(to))
            .on_dismiss(cx.listener(move |this, _, _, cx| {
                this.adding = None;
                this.add_search.clear();
                cx.notify();
            }));
        pop = if below {
            pop.offset_top(px(theme::spacing::POPOVER_OFFSET))
        } else {
            pop.offset_bottom(px(theme::spacing::POPOVER_OFFSET))
        };
        Some((to, pop.into_any_element()))
    }
}

fn add_key(to: AddTo) -> &'static str {
    match to {
        AddTo::Grid => "watch-add",
        AddTo::NewTab => "watch-new-tab",
    }
}

fn quiet_ink() -> gpui::Hsla {
    theme::readable_on(theme::text_muted(), theme::surface(), 4.5)
}

fn stats_line(viewers: Option<u64>, followers: Option<u64>, quiet: gpui::Hsla, stacked: bool) -> Option<Div> {
    if viewers.is_none() && followers.is_none() {
        return None;
    }
    let stat = |count: u64, label: &'static str, dot: bool| {
        let mut group = div().flex().items_center().flex_wrap().gap_x_1().min_w(px(0.)).line_height(px(15.));
        if dot {
            group = group.child(div().flex_none().size(px(6.)).rounded_full().bg(theme::live()));
        }
        group
            .child(widgets::mono(11.5).text_color(quiet).child(widgets::format_count(count)))
            .child(widgets::mono(11.5).text_color(quiet).child(label))
    };
    if stacked {
        let mut col = div().flex().flex_col().gap_0p5().min_w(px(0.));
        if let Some(v) = viewers {
            col = col.child(stat(v, "watching", true));
        }
        if let Some(f) = followers {
            col = col.child(stat(f, "followers", false));
        }
        return Some(col);
    }
    let mut row = div().flex().min_w(px(0.)).items_center().flex_wrap().gap_x_1p5().gap_y_0p5().line_height(px(15.));
    if let Some(v) = viewers {
        row = row.child(stat(v, "watching", true));
    }
    if let Some(f) = followers {
        if viewers.is_some() {
            row = row.child(div().flex_none().text_color(quiet).child("·"));
        }
        row = row.child(stat(f, "followers", false));
    }
    Some(row)
}

fn bar_icon_button(
    id: impl Into<ElementId>,
    icon_name: &str,
    on: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let hovered = crate::hover::is(&id);
    let resting = if on { theme::accent_ink() } else { quiet_ink() };
    let tint = if hovered {
        if on { theme::accent_ink() } else { theme::text() }
    } else {
        resting
    };
    let bg = if on {
        theme::accent().opacity(if hovered { 0.26 } else { 0.18 })
    } else if hovered {
        theme::hover()
    } else {
        gpui::transparent_black()
    };
    crate::hover::track(div().id(id.clone()), id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(theme::spacing::CONTROL_H))
        .rounded(theme::radius_sm())
        .bg(bg)
        .cursor_pointer()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(on_click)
        .child(widgets::icon(icon_name).size(px(18.)).text_color(tint))
}

fn short_url(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    rest.trim_end_matches('/').to_string()
}
