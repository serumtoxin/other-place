use std::time::Instant;

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use twitch::gql::StreamCard;

use super::{TvMode, TvPage};
use crate::components::{self, ChannelInfo};
use crate::nav::{self, NavRequest};
use crate::pages::cards;
use crate::player_view::WatchInfo;
use crate::theme;
use crate::widgets::input::text_field;
use crate::widgets::{self, Popover, Select, Tooltip, icon};

impl TvPage {
    fn channel_links(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let link = |id: &'static str, text: &'static str| {
            widgets::mono(11.)
                .id(id)
                .flex_none()
                .whitespace_nowrap()
                .cursor_pointer()
                .text_color(theme::text_muted())
                .hover(|s| s.text_color(theme::text()))
                .child(text)
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2p5()
            .child(div().size(px(6.)).flex_none().rounded_full().bg(theme::accent()))
            .child(
                widgets::mono(11.)
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(theme::text())
                    .child(if self.channel_no > 0 { format!("ch {:02}", self.channel_no) } else { "ch --".into() }),
            )
            .child(
                link("tv-prev", "← last")
                    .on_click(cx.listener(|this, _, window, cx| this.prev(window, cx)))
                    .tooltip(|_, cx| Tooltip::view("Previous channel (B)", cx)),
            )
            .child(
                link("tv-next", "next →")
                    .text_color(theme::accent_ink())
                    .on_click(cx.listener(|this, _, window, cx| this.flip(window, cx)))
                    .tooltip(|_, cx| Tooltip::view("Next channel (N)", cx)),
            )
    }

    fn category_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let row = |id: (&'static str, usize)| {
            widgets::mono(11.)
                .id(id)
                .flex()
                .items_center()
                .gap_2()
                .h(px(26.))
                .px_2()
                .cursor_pointer()
                .hover(|s| s.bg(theme::hover()))
        };
        let query = self
            .cat_input
            .as_ref()
            .map(|(i, _)| i.read(cx).text().trim().to_lowercase())
            .unwrap_or_default();
        let query_empty = query.is_empty();
        let mut rows: Vec<AnyElement> = Vec::new();
        rows.push(
            row(("tv-cat-surprise", 0))
                .text_color(theme::accent_ink())
                .child("↻ surprise me")
                .child(div().flex_1())
                .child(widgets::mono(10.).text_color(theme::text_dim()).child("a random one"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_category_picker(window, cx);
                    this.pick_category(None, window, cx);
                }))
                .into_any_element(),
        );
        for (i, (name, viewers)) in self.cat_results.iter().take(8).enumerate() {
            let pick = name.clone();
            rows.push(
                row(("tv-cat-result", i))
                    .text_color(theme::text())
                    .child(widgets::fit_text("tv-cat-name", name.to_lowercase(), 1).flex_1().min_w_0())
                    .when_some(*viewers, |d, v| {
                        d.child(widgets::mono(10.).flex_none().text_color(theme::text_dim()).child(widgets::format_count(v)))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_category_picker(window, cx);
                        this.pick_category(Some(pick.clone()), window, cx);
                    }))
                    .into_any_element(),
            );
        }
        if self.cat_search_failed {
            rows.push(
                row(("tv-cat-retry", 0))
                    .text_color(theme::accent_ink())
                    .child("↻ try again")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let query = this.cat_input.as_ref().map(|(i, _)| i.read(cx).text().to_string()).unwrap_or_default();
                        this.search_categories(query, cx);
                    }))
                    .into_any_element(),
            );
        }
        let note = if query_empty {
            None
        } else if self.cat_searching && self.cat_results.is_empty() {
            Some("looking…".to_string())
        } else if self.cat_search_failed {
            crate::search::category_notice(crate::search::SearchStatus::Failed, &query)
        } else if self.cat_needs_sign_in {
            crate::search::category_notice(crate::search::SearchStatus::NeedsSignIn, &query)
        } else if self.cat_results.is_empty() {
            crate::search::category_notice(crate::search::SearchStatus::Empty, &query)
        } else {
            None
        };
        let input = self.cat_input.as_ref().map(|(i, _)| i.clone());
        let content = div()
            .flex()
            .flex_col()
            .when_some(input, |d, input| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .h(px(34.))
                        .border_b(theme::border_px())
                        .border_color(theme::border())
                        .child(icon("search").size(px(12.)).text_color(theme::text_dim()))
                        .child(text_field(&input, window, cx).flex_1().h(px(26.)).font_family(theme::mono_font()).text_size(px(12.))),
                )
            })
            .child(div().flex().flex_col().py_1().children(rows))
            .when_some(note, |d, n| d.child(widgets::mono(10.5).px_2().pb_2().text_color(theme::text_dim()).child(n)));
        div()
            .absolute()
            .top_0()
            .left_0()
            .child(
                Popover::new("tv-cat-menu", content)
                    .anchor(gpui::Anchor::BottomLeft)
                    .priority(theme::z::POPOVER)
                    .width(px(280.))
                    .no_padding()
                    .offset_bottom(px(theme::spacing::POPOVER_OFFSET))
                    .dismiss_key("tv-category")
                    .on_dismiss(cx.listener(|this, _, window, cx| {
                        this.close_category_picker(window, cx);
                    })),
            )
            .into_any_element()
    }

    pub(super) fn render_bars(&self, current: Option<StreamCard>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let progress = self.flip_at.map(|at| {
            let total = self.interval.max(1) as f32;
            let left = at.saturating_duration_since(Instant::now()).as_secs_f32();
            ((total - left) / total).clamp(0., 1.)
        });
        let (channel_info, after_bell) = match current {
            Some(s) => {
                let login = s.login.clone();
                let watch_info = WatchInfo {
                    channel_name: s.display_name.clone(),
                    title: s.title.clone(),
                    game: s.game.clone(),
                    ..WatchInfo::live(&s.login)
                };
                let after = vec![
                    widgets::button("tv-profile", "Channel", widgets::ButtonStyle::Secondary, move |_, _, cx| {
                        nav::navigate(cx, NavRequest::Profile(login.clone()))
                    })
                    .into_any_element(),
                    widgets::button("tv-watch", "Watch this", widgets::ButtonStyle::Primary, move |_, _, cx| {
                        nav::navigate(cx, NavRequest::Watch(watch_info.clone()))
                    })
                    .into_any_element(),
                ];
                let info = ChannelInfo {
                    id_prefix: "tv",
                    login: s.login,
                    display_name: s.display_name,
                    avatar: s.avatar,
                    avatar_size: px(46.),
                    is_live: true,
                    partner: false,
                    following: false,
                    kind_label: None,
                    title: s.title,
                    game: s.game,
                    tags: Vec::new(),
                    viewers: Some(s.viewers),
                    started_at: (!s.started_at.is_empty()).then_some(s.started_at),
                    followers: None,
                    compact: true,
                };
                (Some(info), after)
            }
            None => (None, Vec::new()),
        };
        let info = components::channel_info_bar(channel_info, vec![], after_bell, cx);

        let this = cx.entity();
        let modes = [
            (TvMode::Top, "top", "top 100"),
            (TvMode::Anything, "anything", "anything"),
            (TvMode::Category, "category", "one category"),
            (TvMode::NoPixel, "nopixel", "nopixel"),
        ];
        let current = modes.iter().find(|m| m.0 == self.mode).map_or("top", |m| m.1);
        let mode_select = Select::new(
            "tv-mode",
            modes.iter().map(|(_, v, l)| (SharedString::from(*v), SharedString::from(*l))).collect(),
            current,
            move |v, window, cx| {
                let mode = modes.iter().find(|m| m.1 == v.as_ref()).map_or(TvMode::Top, |m| m.0);
                this.update(cx, |p, cx| p.set_mode(mode, window, cx))
            },
        )
        .compact();
        let mode_tabs = div()
            .flex()
            .items_center()
            .gap_1()
            .child(widgets::mono(10.5).text_color(theme::text_dim()).child("surfing"))
            .child(mode_select);
        let this = cx.entity();
        let intervals: Vec<(SharedString, SharedString)> = [("20", "every 20s"), ("45", "every 45s"), ("90", "every 90s"), ("0", "by hand")]
            .iter()
            .map(|(v, l)| (SharedString::from(*v), SharedString::from(*l)))
            .collect();
        let interval_select = Select::new("tv-interval", intervals, self.interval.to_string(), move |v, window, cx| {
            this.update(cx, |p, cx| {
                p.interval = v.parse().unwrap_or(45);
                p.schedule_flip(window, cx);
                cx.notify();
            })
        })
        .compact();
        let can_pause = self.interval > 0;

        let category_picker = (self.mode == TvMode::Category).then(|| {
            let now = self.category.clone().unwrap_or_else(|| "…".into()).to_lowercase();
            let trigger = widgets::mono(11.)
                .id("tv-category")
                .flex()
                .items_center()
                .gap_1()
                .h(px(theme::spacing::CONTROL_SM_H))
                .px_1p5()
                .min_w_0()
                .font_weight(gpui::FontWeight::BOLD)
                .cursor_pointer()
                .text_color(theme::text())
                .border(theme::border_px())
                .border_color(if self.cat_open { theme::border() } else { gpui::transparent_black() })
                .when(self.cat_open, |d| d.bg(theme::surface()))
                .hover(|s| s.border_color(theme::border()).bg(theme::surface()))
                .child(widgets::fit_quiet(now.clone()).min_w_0())
                .child(icon("search").size(px(11.)).text_color(theme::text_muted()))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.cat_open {
                        this.close_category_picker(window, cx);
                    } else if !crate::clicks::just_dismissed("tv-category") {
                        this.open_category_picker(window, cx);
                    }
                }))
                .tooltip(move |_, cx| Tooltip::with_subtitle("Change category", now.clone(), cx));
            let popup = self.cat_open.then(|| self.category_menu(window, cx));
            div()
                .flex()
                .items_center()
                .gap_1()
                .min_w_0()
                .flex_shrink_1()
                .child(widgets::mono(10.5).flex_none().text_color(theme::text_dim()).child("in"))
                .child(div().relative().min_w_0().child(trigger).children(popup))
        });

        let countdown_text = match self.flip_at {
            Some(at) => format!("next {}", widgets::format_duration(at.saturating_duration_since(Instant::now()).as_secs_f64().ceil())),
            None if self.interval == 0 => "by hand".into(),
            None => "paused".into(),
        };
        let auto = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .when(can_pause, |d| {
                d.child(
                    widgets::icon_button_sm(
                        "tv-auto",
                        if self.auto_paused { "play" } else { "pause" },
                        cx.listener(|this, _, window, cx| this.toggle_auto(window, cx)),
                    )
                    .border_color(theme::border())
                    .tooltip(|_, cx| Tooltip::view("Pause / resume auto-flip (A)", cx)),
                )
            })
            .child(widgets::mono(11.).w(px(64.)).text_color(theme::text_muted()).whitespace_nowrap().child(countdown_text))
            .child(interval_select);

        let tuner = div()
            .flex()
            .flex_none()
            .flex_col()
            .bg(theme::surface_2())
            .border_t(theme::border_px())
            .border_color(theme::border())
            .child(
                div()
                    .h(px(2.))
                    .w_full()
                    .bg(theme::well())
                    .when_some(progress, |d, p| d.child(div().h_full().w(gpui::relative(p)).bg(theme::accent()))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_x_3()
                    .gap_y_1p5()
                    .px_4()
                    .py_1p5()
                    .min_h(px(36.))
                    .min_w_0()
                    .child(self.channel_links(cx))
                    .child(div().w(px(1.)).h(px(16.)).flex_none().bg(theme::border()))
                    .child(div().flex_none().child(mode_tabs))
                    .children(category_picker)
                    .when(cards::page_at_least(theme::breakpoint::WIDE), |d| {
                        d.child(
                            widgets::mono(10.)
                                .flex_1()
                                .flex_basis(px(0.))
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .flex()
                                .justify_end()
                                .text_color(theme::text_dim())
                                .child("n/b channel · a auto · t theater · f fullscreen · p pip"),
                        )
                    })
                    .child(auto),
            );

        vec![info.into_any_element(), tuner.into_any_element()]
    }
}
