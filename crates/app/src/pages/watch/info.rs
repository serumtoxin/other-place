use gpui::{
    AnyElement, AppContext, Context, Focusable, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};

use super::{AddTo, MAX_STREAMS, WatchPage};
use crate::components::{self, ChannelInfo};
use crate::nav::{self, NavRequest};
use crate::pages::cards;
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
        let about_open = self.about_open;
        let kind_label = match info.kind {
            HistoryKind::Stream => None,
            HistoryKind::Vod => Some("Past broadcast"),
            HistoryKind::Clip => Some("Clip"),
        };
        let mut before_bell = vec![
            div()
                .relative()
                .child(
                    widgets::icon_button("add-stream", "grid", cx.listener(|this, _, window, cx| this.toggle_add(AddTo::Grid, window, cx)))
                        .when(!can_add, |b| b.opacity(0.4))
                        .tooltip(move |_, cx| {
                            Tooltip::view(if can_add { "Add another stream to this tab" } else { "Up to 6 streams per tab" }, cx)
                        }),
                )
                .children(info_grid_popover)
                .into_any_element(),
        ];
        if multi {
            // The icon previews the layout the click switches to.
            let (icon_name, tip) = match self.split.flipped() {
                MultistreamLayout::Stacked => ("rows", "Stack the streams: one above the other"),
                MultistreamLayout::SideBySide => ("columns", "Put the streams side by side"),
            };
            if !self.spotlight {
                before_bell.push(
                    widgets::icon_button("split-tiles", icon_name, cx.listener(|this, _, _, cx| this.toggle_split(cx)))
                        .tooltip(move |_, cx| Tooltip::view(tip, cx))
                        .into_any_element(),
                );
            }
            before_bell.push(
                widgets::icon_button_tinted(
                    "combine-chats",
                    "message",
                    if combined { theme::accent_ink() } else { theme::text() },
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
        let after_bell = vec![
            widgets::toggle_button(
                "about-toggle",
                "About",
                about_open,
                cx.listener(|this, _, _, cx| {
                    this.about_open = !this.about_open;
                    cx.notify();
                }),
            )
            .into_any_element(),
            widgets::icon_button_tinted(
                "toggle-vertical",
                "layout-bottom",
                if vertical { theme::accent_ink() } else { theme::text() },
                |_, _, cx| nav::navigate(cx, NavRequest::ToggleVertical),
            )
            .tooltip(move |_, cx| {
                Tooltip::view(
                    if vertical {
                        "Side-by-side layout: put chat beside the video (V)"
                    } else {
                        "Vertical layout: put chat below the video (V)"
                    },
                    cx,
                )
            })
            .into_any_element(),
        ];
        Some(
            components::channel_info_bar(
                Some(ChannelInfo {
                    id_prefix: "watch",
                    login,
                    display_name: info.channel_name,
                    avatar,
                    avatar_size: px(if vertical { 40. } else { 52. }),
                    is_live: is_live && stream.is_some(),
                    partner,
                    following,
                    kind_label,
                    title: info.title,
                    game,
                    tags,
                    viewers: stream.as_ref().map(|s| s.viewers),
                    started_at: stream.as_ref().map(|s| s.started_at.clone()),
                    followers,
                    compact: vertical,
                }),
                before_bell,
                after_bell,
                cx,
            )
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
        Some(
            div()
                .id("watch-about")
                .flex()
                .flex_col()
                .gap_3()
                .px_4()
                .py_3()
                .flex_none()
                .max_h(px(240.))
                .overflow_y_scroll()
                .bg(theme::bg())
                .border_t(theme::border_px())
                .border_color(theme::border())
                .child(widgets::section_title("About"))
                .child(div().max_w(px(760.)).text_size(px(theme::text::LG)).text_color(theme::text()).child(bio))
                .when(!active.links.is_empty(), |d| d.child(cards::social_links("watch-link", &active.links)))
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
            .child(text_field(&input, window, cx))
            .child(div().text_size(px(theme::text::MD)).text_color(theme::text_dim()).child(hint))
            .when_some(notice, |d, text| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap_2()
                        .child(div().text_size(px(theme::text::MD)).text_color(theme::text_dim()).child(text))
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
                    .px_2()
                    .py_1()
                    .rounded(theme::radius_sm())
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::hover()))
                    .child(widgets::avatar(avatar, px(24.)))
                    .child(widgets::fit_name("pick-name", name).flex_1().min_w_0().text_size(px(theme::text::LG)).text_color(theme::text()))
                    .child(
                        widgets::mono(theme::text::SM)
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
