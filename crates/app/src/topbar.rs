use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use gpui::{
    AppContext, AsyncApp, Context, Entity, FontWeight, Focusable, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Render, StatefulInteractiveElement, Styled,
    Subscription, Task, WeakEntity, Window, WindowControlArea, div, prelude::*, px,
};
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
use gpui::{CursorStyle, Decorations, ResizeEdge};
use twitch::helix::ChannelResult;

use crate::nav::{self, NavRequest};
use crate::player_view::WatchInfo;
use crate::runtime;
use crate::search::{self, SearchOutcome, SearchStatus};
use crate::sidebar::ActivePage;
use crate::state::AppState;
use crate::theme;
use crate::widgets::input::{InputEvent, TextInput};
use crate::widgets::{self, Tooltip};

pub struct TopBar {
    search: Entity<TextInput>,
    results: Vec<ChannelResult>,
    selected: usize,
    open: bool,
    search_open: bool,
    search_state: SearchStatus,
    search_query: String,
    search_task: Option<Task<()>>,
    app_state: Entity<AppState>,
    pub can_go_back: bool,
    pub active: ActivePage,
    pub watching: bool,
    menu_open: bool,
    _subs: Vec<Subscription>,
}

impl TopBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Search channels…", cx));
        let app_state = AppState::global(cx);
        let subs = vec![
            cx.subscribe_in(&search, window, Self::on_search_event),
            cx.observe(&app_state, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
            cx.observe_window_bounds(window, |this: &mut TopBar, _, cx| {
                this.menu_open = false;
                cx.notify();
            }),
        ];
        Self {
            search,
            results: Vec::new(),
            selected: 0,
            open: false,
            search_open: false,
            search_state: SearchStatus::Idle,
            search_query: String::new(),
            search_task: None,
            app_state,
            can_go_back: false,
            active: ActivePage::Browse,
            watching: false,
            menu_open: false,
            _subs: subs,
        }
    }

    fn on_search_event(&mut self, input: &Entity<TextInput>, ev: &InputEvent, _: &mut Window, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Changed => {
                let q = input.read(cx).text().trim().to_string();
                if q.is_empty() {
                    self.results.clear();
                    self.selected = 0;
                    self.open = false;
                    self.search_state = SearchStatus::Idle;
                    self.search_query.clear();
                    self.search_task = None;
                    cx.notify();
                    return;
                }
                self.open = true;
                self.run_search(q, cx);
            }
            InputEvent::Down if !self.results.is_empty() => {
                self.selected = (self.selected + 1) % self.results.len();
                cx.notify();
            }
            InputEvent::Up if !self.results.is_empty() => {
                self.selected = (self.selected + self.results.len() - 1) % self.results.len();
                cx.notify();
            }
            InputEvent::Submit => {
                let text = input.read(cx).text().trim().trim_start_matches('@').to_string();
                let login = self
                    .results
                    .get(self.selected)
                    .map(|r| r.login.clone())
                    .unwrap_or_else(|| text.rsplit('/').next().unwrap_or(&text).to_lowercase());
                if !login.is_empty() {
                    self.close(cx);
                    nav::navigate(cx, NavRequest::Profile(login));
                }
            }
            InputEvent::Escape => self.close(cx),
            InputEvent::Blurred => {
                cx.spawn(async move |this: WeakEntity<TopBar>, cx: &mut AsyncApp| {
                    cx.background_executor().timer(Duration::from_millis(200)).await;
                    this.update(cx, |this, cx| {
                        this.open = false;
                        this.search_open = false;
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            InputEvent::Focused if !self.search_query.is_empty() => {
                self.open = true;
                cx.notify();
            }
            _ => {}
        }
    }

    fn run_search(&mut self, query: String, cx: &mut Context<Self>) {
        self.results.clear();
        self.selected = 0;
        self.search_query = query.clone();
        self.search_state = SearchStatus::Loading;
        let helix = self.app_state.read(cx).helix.clone();
        self.search_task = Some(cx.spawn(async move |this: WeakEntity<TopBar>, cx: &mut AsyncApp| {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let outcome = runtime::spawn(async move { search::search_channels(helix, query).await }).await;
            let state = SearchStatus::of(&outcome);
            let results: Vec<ChannelResult> = match outcome {
                SearchOutcome::Results(list) => list.into_iter().take(widgets::channel_search::MAX_RESULTS).collect(),
                SearchOutcome::NeedsSignIn | SearchOutcome::Failed => Vec::new(),
            };
            this.update(cx, |this, cx| {
                this.search_state = state;
                this.results = results;
                this.selected = 0;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.search_open = false;
        self.results.clear();
        self.selected = 0;
        self.search_state = SearchStatus::Idle;
        self.search_query.clear();
        self.search_task = None;
        self.search.update(cx, |i, cx| i.set_text("", cx));
        cx.notify();
    }
}

impl Render for TopBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_bar(window, cx)
    }
}

impl TopBar {
    fn render_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let focused = self.search.read(cx).is_focused(window);
        let state = self.app_state.read(cx);
        let me = state.me.clone();
        let results_w = 420_f32.min((f32::from(window.viewport_size().width) - 40.).max(240.));

        let show_panel = self.open && self.search_state != SearchStatus::Idle && !self.search_query.is_empty();
        let results = show_panel.then(|| {
            let mut panel = widgets::popover_surface("search-results")
                .absolute()
                .top(px(34.))
                .right_0()
                .w(px(results_w))
                .p(px(theme::spacing::POPOVER_MENU_PAD));
            let rows: Vec<gpui::AnyElement> = if self.search_state == SearchStatus::Results {
                self.results
                    .iter()
                    .enumerate()
                    .map(|(i, r)| {
                        let login = r.login.clone();
                        let watch_login = r.login.clone();
                        let live = r.live;
                        let detail = if r.live {
                            if r.game.is_empty() { "Live".to_string() } else { format!("Live · {}", r.game) }
                        } else {
                            format!("@{}", r.login)
                        };
                        div()
                            .id(("result", i))
                            .flex()
                            .items_center()
                            .gap_2()
                            .p_1p5()
                            .rounded(theme::radius_sm())
                            .cursor_pointer()
                            .when(i == self.selected, |d| d.bg(theme::accent_soft()))
                            .hover(|s| s.bg(theme::hover()))
                            .child(widgets::live_avatar(r.avatar.clone(), px(32.), live))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(widgets::fit_name("result-name", r.display_name.clone()).text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme::text()))
                                    .child(widgets::fit_text("detail", detail, 1).text_xs().text_color(theme::text_muted())),
                            )
                            .when(live, |d| {
                                d.child(
                                    widgets::button(("watch-result", i), "Watch", widgets::ButtonStyle::Primary, cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.close(cx);
                                        nav::navigate(cx, NavRequest::Watch(WatchInfo::live(&watch_login)));
                                    }))
                                    .h(px(24.)),
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close(cx);
                                nav::navigate(cx, NavRequest::Profile(login.clone()));
                            }))
                            .into_any_element()
                    })
                    .collect()
            } else {
                Vec::new()
            };
            panel = panel.children(rows);
            if let Some(text) = search::channel_notice(self.search_state, &self.search_query, "Press Enter to open the channel you typed.") {
                let mut notice = div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_2()
                    .p_1p5()
                    .child(div().text_xs().text_color(theme::text_dim()).child(text));
                if search::can_retry(self.search_state) {
                    notice = notice.child(widgets::button("search-retry", "try again", widgets::ButtonStyle::Secondary, cx.listener(|this, _, _, cx| {
                        let q = this.search.read(cx).text().trim().to_string();
                        if !q.is_empty() {
                            this.run_search(q, cx);
                        }
                    })));
                }
                panel = panel.child(notice);
            }
            panel
        });

        let chrome = chrome(window);
        let right = controls_width(window);
        let width = f32::from(window.viewport_size().width);
        let mark_w = f32::from(crate::app_icon::size(mark_height(chrome), mark_height(chrome)).width);
        let name_chars = me.as_ref().map(|m| unicode_segmentation::UnicodeSegmentation::graphemes(widgets::shorten_name(&m.login).as_ref(), true).count());
        let fit = Fit::pick(width, left_pad(chrome), mark_w, right, name_chars, self.watching);
        self.masthead(chrome, fit, window, focused, me, results, cx)
    }

    fn pages_menu(&self, active: ActivePage, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut pages: Vec<(&'static str, &'static str, bool, NavRequest)> = vec![
            ("grid", "browse", active == ActivePage::Browse, NavRequest::Browse),
            ("heart", "following", active == ActivePage::Following, NavRequest::Following),
            ("tv", "tv", active == ActivePage::Tv, NavRequest::Tv),
            ("history", "history", active == ActivePage::History, NavRequest::History),
        ];
        if self.watching {
            pages.push(("play", "watching", active == ActivePage::Watch, NavRequest::ResumeWatch));
        }
        pages.push(("settings", "settings", false, NavRequest::Settings));
        let menu = self.menu_open.then(|| {
            gpui::deferred(
                widgets::popover_surface("topbar-pages-menu")
                    .absolute()
                    .top(px(52.))
                    .left(px(-4.))
                    .min_w(px(180.))
                    .p(px(theme::spacing::POPOVER_MENU_PAD))
                    .on_mouse_down_out(cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                        if this.menu_open {
                            crate::clicks::dismissed("topbar-pages");
                            this.menu_open = false;
                            cx.notify();
                        }
                    }))
                    .children(pages.into_iter().enumerate().map(|(i, (icon_name, label, on, req))| {
                        let req = req.clone();
                        widgets::menu_item(("topbar-page", i), icon_name, label, cx.listener(move |this, _, _, cx| {
                            this.menu_open = false;
                            cx.notify();
                            nav::navigate(cx, req.clone());
                        }))
                        .when(on, |d| d.text_color(theme::accent_ink()).font_weight(FontWeight::BOLD))
                    })),
            )
            .with_priority(theme::z::MENU)
        });
        div()
            .relative()
            .flex()
            .flex_none()
            .h_full()
            .items_center()
            .child(
                widgets::mono(12.5)
                    .id("nav-pages")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .cursor_pointer()
                    .text_color(if self.menu_open { theme::text() } else { theme::text_muted() })
                    .hover(|s| s.text_color(theme::text()))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child("pages")
                    .child(widgets::icon("chevron-down").size(px(10.)).text_color(if self.menu_open { theme::text() } else { theme::text_muted() }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !crate::clicks::just_dismissed("topbar-pages") {
                            this.menu_open = !this.menu_open;
                            cx.notify();
                        }
                    })),
            )
            .children(menu)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn masthead(
        &self,
        chrome: Chrome,
        fit: Fit,
        window: &Window,
        focused: bool,
        me: Option<twitch::helix::User>,
        results: Option<gpui::Stateful<gpui::Div>>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let link = |id: &'static str, label: &'static str, active: bool, req: NavRequest| {
            widgets::mono(12.5)
                .id(id)
                .flex()
                .flex_none()
                .flex_col()
                .items_center()
                .gap(px(5.))
                .pt(px(9.))
                .cursor_pointer()
                .text_color(if active { theme::text() } else { theme::text_muted() })
                .hover(|s| s.text_color(theme::text()))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(label)
                .child(div().size(px(4.)).rounded_full().when(active, |d| d.bg(theme::accent())))
                .on_click(move |_, _, cx| nav::navigate(cx, req.clone()))
        };
        let visible = self.app_state.read(cx).settings.layout.chat_visible;
        let a = self.active;
        let searching = fit.search.is_none() && self.search_open;
        let mark = if fit.chat_label { mark_height(chrome) } else { 28. };
        let buttons = window_buttons(window);
        div()
            .id("topbar")
            .relative()
            .size_full()
            .flex()
            .items_center()
            .gap(px(fit.gap))
            .pl(px(left_pad(chrome)))
            .pr(px(if buttons.is_some() { 0. } else if fit.chat_label { 20. } else { 12. }))
            .bg(theme::bg())
            .map(window_drag_area)
            .child(
                div()
                    .id("masthead-home")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| nav::navigate(cx, NavRequest::Browse))
                    .child({
                        let icon = crate::app_icon::size(mark, mark);
                        gpui::img(crate::app_icon::image()).w(icon.width).h(icon.height).flex_none()
                    })
                    .when(fit.wordmark, |d| {
                        d.child(
                            widgets::mono(14.)
                                .flex()
                                .text_color(theme::text())
                                .child("other")
                                .child(div().text_color(theme::accent_ink()).child("."))
                                .child("place"),
                        )
                    }),
            )
            .when(!searching, |d| {
                d.child(if fit.nav_menu {
                    self.pages_menu(a, cx)
                } else {
                    div()
                        .id("topbar-nav")
                        .flex()
                        .items_center()
                        .min_w_0()
                        .flex_shrink_1()
                        .overflow_x_scroll()
                        .gap(px(fit.nav_gap))
                        .child(link("nav-browse", "browse", a == ActivePage::Browse, NavRequest::Browse))
                        .child(link("nav-following", "following", a == ActivePage::Following, NavRequest::Following))
                        .child(link("nav-tv", "tv", a == ActivePage::Tv, NavRequest::Tv))
                        .child(link("nav-history", "history", a == ActivePage::History, NavRequest::History))
                        .when(self.watching, |d| d.child(link("nav-watching", "watching", a == ActivePage::Watch, NavRequest::ResumeWatch)))
                        .child(link("nav-settings", "settings", false, NavRequest::Settings))
                        .into_any_element()
                })
                .child(
                    widgets::mono(12.5)
                        .id("back")
                        .flex_none()
                        .cursor_pointer()
                        .text_color(if self.can_go_back { theme::text_muted() } else { theme::text_dim().opacity(0.5) })
                        .hover(|s| s.text_color(theme::text()))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(if fit.back_label { "← back" } else { "←" })
                        .when(!fit.back_label, |d| d.tooltip(|_, cx| Tooltip::view("Back", cx)))
                        .on_click(|_, _, cx| nav::navigate(cx, NavRequest::Back)),
                )
                .child(div().flex_1())
            })
            .child(match fit.search {
                None if !searching => div()
                    .id("search-open")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(28.))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(widgets::icon("search").size(px(15.)).text_color(theme::text_muted()))
                    .tooltip(|_, cx| Tooltip::view("Search channels", cx))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.search_open = true;
                        let fh = this.search.focus_handle(cx);
                        window.focus(&fh, cx);
                        cx.notify();
                    }))
                    .into_any_element(),
                _ => div()
                    .relative()
                    .when(searching, |d| d.flex_1().min_w_0())
                    .child(
                        widgets::mono(12.5)
                            .id("search-box")
                            .flex()
                            .items_center()
                            .gap_2()
                            .when_some(fit.search, |d, w| d.w(px(w)))
                            .when(searching, |d| d.w_full())
                            .h(px(26.))
                            .text_color(theme::text())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(div().text_color(if focused { theme::accent_ink() } else { theme::text_dim() }).child("/"))
                            .child(div().flex_1().child(self.search.clone())),
                    )
                    .children(results.map(|r| gpui::deferred(r).with_priority(theme::z::MENU)))
                    .into_any_element(),
            })
            .child(
                widgets::mono(12.5)
                    .id("toggle-chat-panel")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .text_color(if visible { theme::text() } else { theme::text_muted() })
                    .hover(|s| s.text_color(theme::text()))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().size(px(6.)).rounded_full().border(theme::border_px()).border_color(theme::text_muted()).when(visible, |d| d.bg(theme::text()).border_color(theme::text())))
                    .when(fit.chat_label, |d| d.child("chat"))
                    .when(!fit.chat_label, |d| d.tooltip(|_, cx| Tooltip::view("Toggle chat", cx)))
                    .on_click(|_, _, cx| nav::navigate(cx, NavRequest::ToggleChat)),
            )
            .child(match me {
                Some(me) => {
                    let login = me.login.clone();
                    widgets::mono(12.5)
                        .id("my-profile")
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .text_color(theme::text_muted())
                        .hover(|s| s.text_color(theme::text()))
                        .child(widgets::avatar(me.profile_image_url.clone(), px(22.)))
                        .when(fit.account_name, |d| d.child(widgets::fit_quiet(format!("@{}", widgets::shorten_name(&me.login))).max_w(px(ACCOUNT_NAME_MAX))))
                        .when(!fit.account_name || matches!(widgets::shorten_name(&me.login), std::borrow::Cow::Owned(_)), |d| {
                            let tip = format!("Your channel (@{})", me.login);
                            d.tooltip(move |_, cx| widgets::Tooltip::view(tip.clone(), cx))
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Profile(login.clone())))
                        .into_any_element()
                }
                None => widgets::mono(12.5)
                    .id("signin")
                    .flex_none()
                    .cursor_pointer()
                    .text_color(theme::accent_ink())
                    .hover(|s| s.underline())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child("sign in →")
                    .on_click(|_, _, cx| nav::navigate(cx, NavRequest::Settings))
                    .into_any_element(),
            })
            .children(buttons)
            .into_any_element()
    }
}

pub fn height() -> f32 {
    56.
}

const ACCOUNT_NAME_MAX: f32 = (1 + widgets::NAME_MAX) as f32 * 7.5;

fn mark_height(chrome: Chrome) -> f32 {
    if chrome == Chrome::Mac { 40. } else { RAIL_MARK_HEIGHT }
}

#[derive(Clone, Copy)]
struct Fit {
    gap: f32,
    nav_gap: f32,
    wordmark: bool,
    back_label: bool,
    search: Option<f32>,
    account_name: bool,
    chat_label: bool,
    nav_menu: bool,
}

const fn tier(
    gap: f32,
    nav_gap: f32,
    wordmark: bool,
    back_label: bool,
    search: Option<f32>,
    account_name: bool,
    chat_label: bool,
) -> Fit {
    let _ = gap;
    Fit { gap, nav_gap, wordmark, back_label, search, account_name, chat_label, nav_menu: false }
}

const NARROW_MENU: Fit = Fit {
    gap: 8.,
    nav_gap: 6.,
    wordmark: false,
    back_label: false,
    search: None,
    account_name: false,
    chat_label: false,
    nav_menu: true,
};

const FITS: [Fit; 9] = [
    tier(24., 20., true, true, Some(240.), true, true),
    tier(24., 20., true, true, Some(170.), true, true),
    tier(24., 20., false, true, Some(170.), true, true),
    tier(24., 20., false, false, Some(170.), true, true),
    tier(24., 20., false, false, None, true, true),
    tier(16., 14., false, false, None, true, true),
    tier(16., 14., false, false, None, false, true),
    tier(12., 8., false, false, None, false, true),
    tier(8., 6., false, false, None, false, false),
];

impl Fit {
    fn pick(width: f32, left: f32, mark: f32, right: f32, account: Option<usize>, watching: bool) -> Fit {
        FITS.into_iter().find(|f| f.width(left, mark, right, account, watching) + 16. <= width).unwrap_or(NARROW_MENU)
    }

    fn width(&self, left: f32, mark: f32, right: f32, account: Option<usize>, watching: bool) -> f32 {
        const MONO_12_5: f32 = 7.5;
        const MONO_14: f32 = MONO_12_5 * 14. / 12.5;
        let nav = if self.nav_menu {
            5. * MONO_12_5 + 4. + 10.
        } else {
            32. * MONO_12_5 + 4. * self.nav_gap + if watching { 8. * MONO_12_5 + self.nav_gap } else { 0. }
        };
        let mark_w = if self.chat_label { mark } else { f32::from(crate::app_icon::size(28., 28.).width) };
        let widths = [
            Some(mark_w + if self.wordmark { 8. + 11. * MONO_14 } else { 0. }),
            Some(nav),
            Some(if self.back_label { 6. * MONO_12_5 } else { MONO_12_5 }),
            Some(self.search.unwrap_or(28.)),
            Some(if self.chat_label { 6. + 6. + 4. * MONO_12_5 } else { 14. }),
            Some(match account {
                Some(chars) if self.account_name => 22. + 8. + ((1 + chars) as f32 * MONO_12_5).min(ACCOUNT_NAME_MAX),
                Some(_) => 22.,
                None => 9. * MONO_12_5,
            }),
            (right > 0.).then_some(right),
        ];
        let items = widths.iter().flatten();
        let count = items.clone().count() as f32;
        let end = if right > 0. { 0. } else if self.chat_label { 20. } else { 12. };
        left + items.sum::<f32>() + self.gap * count + end
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Chrome {
    Mac,
    System,
    Own,
}

pub fn chrome(window: &Window) -> Chrome {
    #[cfg(target_os = "macos")]
    {
        let _ = window;
        Chrome::Mac
    }
    #[cfg(target_os = "windows")]
    {
        let _ = window;
        Chrome::Own
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    match window.window_decorations() {
        Decorations::Server => Chrome::System,
        Decorations::Client { .. } => Chrome::Own,
    }
}

const RAIL_MARK_HEIGHT: f32 = 32.;

fn left_pad(chrome: Chrome) -> f32 {
    match chrome {
        Chrome::Mac => 88.,
        _ => (crate::sidebar::width(true) - f32::from(crate::app_icon::size(RAIL_MARK_HEIGHT, RAIL_MARK_HEIGHT).width)) / 2.,
    }
}

const WIN_BUTTON_WIDTH: f32 = 46.;
const CSD_BUTTON: f32 = theme::spacing::CONTROL_H;
const CSD_BUTTON_GAP: f32 = 4.;
const CSD_BUTTONS_PAD: f32 = 8.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cap {
    Min,
    Max,
    Close,
}

fn caps(window: &Window) -> Vec<Cap> {
    if cfg!(target_os = "windows") {
        return vec![Cap::Min, Cap::Max, Cap::Close];
    }
    let controls = window.window_controls();
    let mut caps = Vec::new();
    if controls.minimize {
        caps.push(Cap::Min);
    }
    if controls.maximize {
        caps.push(Cap::Max);
    }
    caps.push(Cap::Close);
    caps
}

pub fn controls_width(window: &Window) -> f32 {
    if chrome(window) != Chrome::Own {
        return 0.;
    }
    let n = caps(window).len() as f32;
    if cfg!(target_os = "windows") {
        n * WIN_BUTTON_WIDTH
    } else {
        n * CSD_BUTTON + (n - 1.) * CSD_BUTTON_GAP + CSD_BUTTONS_PAD
    }
}

pub fn buttons_room(window: &Window) -> (f32, f32) {
    match chrome(window) {
        Chrome::Mac => (left_pad(Chrome::Mac), 0.),
        _ => (0., controls_width(window)),
    }
}

pub fn window_buttons(window: &Window) -> Option<gpui::Div> {
    if chrome(window) != Chrome::Own {
        return None;
    }
    let windows = cfg!(target_os = "windows");
    let maximized = window.is_maximized();
    let button = |id: &'static str, icon: &'static str, area: WindowControlArea, hover: gpui::Hsla| {
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(widgets::icon(icon).size(px(14.)).text_color(theme::text_muted()))
            .map(|d| {
                if windows {
                    d.w(px(WIN_BUTTON_WIDTH)).h_full().window_control_area(area).occlude()
                } else {
                    d.size(px(CSD_BUTTON)).rounded(theme::radius_sm()).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                }
            })
    };
    let mut row = div().flex().flex_none().items_center().gap(px(if windows { 0. } else { CSD_BUTTON_GAP }));
    row = if windows { row.h_full() } else { row.pr(px(CSD_BUTTONS_PAD)) };
    for cap in caps(window) {
        row = row.child(match cap {
            Cap::Min => {
                let b = button("window-min", "window-min", WindowControlArea::Min, theme::hover());
                if windows { b } else { b.on_click(|_, window, _| window.minimize_window()) }
            }
            Cap::Max => {
                let b = button(
                    "window-max",
                    if maximized { "window-restore" } else { "window-max" },
                    WindowControlArea::Max,
                    theme::hover(),
                );
                if windows { b } else { b.on_click(|_, window, _| window.zoom_window()) }
            }
            Cap::Close => {
                let b = button("window-close", "x", WindowControlArea::Close, theme::danger().alpha(0.25));
                if windows { b } else { b.on_click(|_, window, _| window.remove_window()) }
            }
        });
    }
    Some(row)
}

/// The thickness of the resize strip the app draws inside each window edge.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const RESIZE_EDGE: f32 = 4.;
/// The size of the corner grips, which reach further in than the edge strips.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const RESIZE_CORNER: f32 = 12.;

/// How far in from a window edge the app's own resize grips reach.
///
/// Content that sits flush against an edge it can be resized from has to keep
/// clear of this, or the grip (which is hit-tested above everything) quietly
/// swallows the clicks meant for it. Zero wherever the window frame, and with
/// it the grips, belong to the system.
pub fn grip_room(window: &Window) -> f32 {
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    if matches!(window.window_decorations(), Decorations::Client { .. })
        && !window.is_maximized()
        && !window.is_fullscreen()
    {
        return RESIZE_CORNER;
    }
    let _ = window;
    0.
}

pub fn resize_handles(window: &Window) -> Vec<gpui::AnyElement> {
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    if let Decorations::Client { tiling } = window.window_decorations()
        && !window.is_maximized()
        && !window.is_fullscreen()
    {
        const EDGE: f32 = RESIZE_EDGE;
        const CORNER: f32 = RESIZE_CORNER;
        let handle = |id: &'static str, edge: ResizeEdge, cursor: CursorStyle| {
            div().id(id).absolute().occlude().cursor(cursor).on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.start_window_resize(edge);
                cx.stop_propagation();
            })
        };
        let mut out = Vec::new();
        if !tiling.top {
            out.push(handle("resize-top", ResizeEdge::Top, CursorStyle::ResizeUpDown).top_0().left(px(CORNER)).right(px(CORNER)).h(px(EDGE)).into_any_element());
        }
        if !tiling.bottom {
            out.push(handle("resize-bottom", ResizeEdge::Bottom, CursorStyle::ResizeUpDown).bottom_0().left(px(CORNER)).right(px(CORNER)).h(px(EDGE)).into_any_element());
        }
        if !tiling.left {
            out.push(handle("resize-left", ResizeEdge::Left, CursorStyle::ResizeLeftRight).left_0().top(px(CORNER)).bottom(px(CORNER)).w(px(EDGE)).into_any_element());
        }
        if !tiling.right {
            out.push(handle("resize-right", ResizeEdge::Right, CursorStyle::ResizeLeftRight).right_0().top(px(CORNER)).bottom(px(CORNER)).w(px(EDGE)).into_any_element());
        }
        if !tiling.top && !tiling.left {
            out.push(handle("resize-top-left", ResizeEdge::TopLeft, CursorStyle::ResizeUpLeftDownRight).top_0().left_0().size(px(CORNER)).into_any_element());
        }
        if !tiling.top && !tiling.right {
            out.push(handle("resize-top-right", ResizeEdge::TopRight, CursorStyle::ResizeUpRightDownLeft).top_0().right_0().size(px(CORNER)).into_any_element());
        }
        if !tiling.bottom && !tiling.left {
            out.push(handle("resize-bottom-left", ResizeEdge::BottomLeft, CursorStyle::ResizeUpRightDownLeft).bottom_0().left_0().size(px(CORNER)).into_any_element());
        }
        if !tiling.bottom && !tiling.right {
            out.push(handle("resize-bottom-right", ResizeEdge::BottomRight, CursorStyle::ResizeUpLeftDownRight).bottom_0().right_0().size(px(CORNER)).into_any_element());
        }
        return out;
    }
    let _ = window;
    Vec::new()
}

fn titlebar_double_click(window: &Window) {
    #[cfg(target_os = "macos")]
    window.titlebar_double_click();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    if matches!(window.window_decorations(), Decorations::Client { .. }) && window.window_controls().maximize {
        window.zoom_window();
    }
    #[cfg(target_os = "windows")]
    let _ = window;
}

fn titlebar_menu(window: &Window, position: gpui::Point<gpui::Pixels>) {
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    if matches!(window.window_decorations(), Decorations::Client { .. }) && window.window_controls().window_menu {
        window.show_window_menu(position);
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let _ = (window, position);
}

static DRAG: AtomicU8 = AtomicU8::new(DRAG_NONE);
const DRAG_NONE: u8 = 0;
const DRAG_NATIVE: u8 = 1;
const DRAG_HAND: u8 = 2;

pub fn window_drag_area(d: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    d.window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, |ev, window, _| {
            let double = crate::clicks::double_on("titlebar");
            if ev.click_count >= 2 && double {
                DRAG.store(DRAG_NONE, Ordering::Relaxed);
                titlebar_double_click(window);
            } else if ev.click_count >= 2 && cfg!(target_os = "macos") {
                crate::mac::begin_hand_drag(window);
                DRAG.store(DRAG_HAND, Ordering::Relaxed);
            } else {
                DRAG.store(DRAG_NATIVE, Ordering::Relaxed);
            }
        })
        .on_mouse_down(MouseButton::Right, |ev, window, _| titlebar_menu(window, ev.position))
        .on_mouse_up(MouseButton::Left, |_, _, _| DRAG.store(DRAG_NONE, Ordering::Relaxed))
        .on_mouse_up_out(MouseButton::Left, |_, _, _| DRAG.store(DRAG_NONE, Ordering::Relaxed))
        .on_mouse_move(|ev, window, _| {
            if ev.dragging()
                && DRAG.compare_exchange(DRAG_NATIVE, DRAG_NONE, Ordering::Relaxed, Ordering::Relaxed).is_ok()
            {
                crate::mac::drag_window(window);
            }
        })
        .child(
            gpui::canvas(
                |_, _, _| (),
                |_, _, window, _| {
                    window.on_mouse_event(|ev: &gpui::MouseMoveEvent, phase, window, cx| {
                        if phase == gpui::DispatchPhase::Bubble && ev.dragging() && DRAG.load(Ordering::Relaxed) == DRAG_HAND {
                            crate::mac::hand_drag(window, cx);
                        }
                    })
                },
            )
            .absolute()
            .size_0(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tier_of(width: f32, right: f32, account: Option<usize>, watching: bool) -> usize {
        let fit = Fit::pick(width, 3., 42., right, account, watching);
        FITS.iter().position(|f| f.gap == fit.gap && f.nav_gap == fit.nav_gap && f.wordmark == fit.wordmark && f.back_label == fit.back_label && f.search == fit.search && f.account_name == fit.account_name && f.chat_label == fit.chat_label && f.nav_menu == fit.nav_menu).unwrap_or(FITS.len())
    }

    #[test]
    fn narrower_windows_never_show_more() {
        for (right, account) in [(0., Some(10)), (0., None), (110., Some(25)), (138., Some(10))] {
            for watching in [false, true] {
                let mut last = 0;
                for width in (500..=1700).rev().step_by(10) {
                    let tier = tier_of(width as f32, right, account, watching);
                    assert!(tier >= last, "{width}px lands on tier {tier}, after {last} at a wider size");
                    last = tier;
                }
            }
        }
    }

    #[test]
    fn narrow_widths_swap_the_page_links_for_a_menu() {
        for (right, account, watching) in [(0., None, false), (0., Some(10), true), (138., None, false), (104., Some(10), true)] {
            let fit = Fit::pick(440., 3.2, 41.56, right, account, watching);
            assert!(fit.nav_menu, "440px with right={right} should use the pages menu");
            let estimate = fit.width(3.2, 41.56, right, account, watching);
            assert!(estimate + 16. <= 440., "pages menu estimate {estimate} should fit 440px");
        }
        assert!(!Fit::pick(900., 88., 51.94, 0., None, false).nav_menu);
    }

    #[test]
    fn normal_widths_show_everything_and_half_a_screen_still_fits() {
        assert_eq!(tier_of(1416., 0., Some(10), false), 0);
        for watching in [false, true] {
            let tier = tier_of(700., 0., Some(10), watching);
            assert!(FITS[tier].width(3., 42., 0., Some(10), watching) <= 700., "tier {tier} is estimated too wide for 700px");
            let tier = tier_of(700., 110., Some(10), watching);
            assert!(FITS[tier].width(3., 42., 110., Some(10), watching) <= 700., "tier {tier} is estimated too wide for 700px with buttons");
        }
    }
}
