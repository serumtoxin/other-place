mod chat;
mod general;
mod notifications;

use gpui::{
    AnyElement, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::*, px,
};

use crate::settings::Settings;
use crate::state::AppState;
use crate::theme;
use crate::widgets;
use crate::widgets::input::{InputEvent, TextInput};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Appearance,
    Account,
    Chat,
    Emotes,
    Badges,
    Filters,
    Player,
    Notifications,
    Users,
}

impl Tab {
    const ALL: [Tab; 9] = [
        Tab::Appearance,
        Tab::Account,
        Tab::Chat,
        Tab::Emotes,
        Tab::Badges,
        Tab::Filters,
        Tab::Player,
        Tab::Notifications,
        Tab::Users,
    ];

    fn label(self) -> &'static str {
        match self {
            Tab::Appearance => "Appearance",
            Tab::Account => "Account",
            Tab::Chat => "Chat",
            Tab::Emotes => "Emotes",
            Tab::Badges => "Badges",
            Tab::Filters => "Filters & alerts",
            Tab::Player => "Player",
            Tab::Notifications => "Notifications",
            Tab::Users => "Marked users",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Tab::Appearance => "palette",
            Tab::Account => "user",
            Tab::Chat => "message",
            Tab::Emotes => "smile",
            Tab::Badges => "shield",
            Tab::Filters => "eye",
            Tab::Player => "play",
            Tab::Notifications => "bell",
            Tab::Users => "users",
        }
    }

    fn blurb(self) -> &'static str {
        match self {
            Tab::Appearance => "Washi, night or OLED",
            Tab::Account => "Your Twitch login",
            Tab::Chat => "How chat looks and loads",
            Tab::Emotes => "Emote providers and suggestions while typing",
            Tab::Badges => "Which badges show next to names",
            Tab::Filters => "Hidden phrases and chat sounds",
            Tab::Player => "Playback, ads and the chat overlay",
            Tab::Notifications => "Go-live and game-change alerts",
            Tab::Users => "Friends, known users, watch list and notes",
        }
    }
}

const SIDE_NAV_W: f32 = 210.;
const CONTENT_MAX_W: f32 = 780.;

pub struct SettingsPage {
    app_state: Entity<AppState>,
    web_token: Entity<TextInput>,
    phrase_input: Entity<TextInput>,
    tab: Tab,
    fonts: Vec<SharedString>,
    _subs: Vec<Subscription>,
}

impl SettingsPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let app_state = AppState::global(cx);
        let current_token = app_state.read(cx).settings.player.web_token.clone();
        let web_token = cx.new(|cx| {
            let mut i = TextInput::new("auth-token cookie (optional)", cx);
            i.masked = true;
            i.set_text(current_token, cx);
            i
        });
        let mut fonts: Vec<SharedString> = cx
            .text_system()
            .all_font_names()
            .into_iter()
            .filter(|f| !f.starts_with('.'))
            .map(SharedString::from)
            .collect();
        fonts.sort_by_key(|f| f.to_lowercase());
        fonts.dedup();
        let phrase_input = cx.new(|cx| TextInput::new("Word or phrase to hide", cx));
        let subs = vec![
            cx.subscribe_in(&phrase_input, window, |this: &mut SettingsPage, input, ev: &InputEvent, _, cx| {
                if *ev == InputEvent::Submit {
                    this.add_phrase(input.clone(), cx);
                }
            }),
            cx.observe(&app_state, |_, _, cx| cx.notify()),
            cx.subscribe_in(&web_token, window, |this: &mut SettingsPage, input, ev: &InputEvent, _, cx| {
                if *ev == InputEvent::Changed {
                    let v = input.read(cx).text().trim().to_string();
                    this.app_state.update(cx, |s, cx| s.update_settings(cx, |st| st.player.web_token = v));
                }
            }),
        ];
        Self { app_state, web_token, phrase_input, tab: Tab::Appearance, fonts, _subs: subs }
    }

    fn update_filters(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut crate::settings::ChatFilters)) {
        self.app_state.update(cx, |s, cx| s.update_settings(cx, |st| f(&mut st.chat.filters)));
    }

    fn add_phrase(&mut self, input: Entity<TextInput>, cx: &mut Context<Self>) {
        let phrase = input.read(cx).text().trim().to_string();
        if phrase.is_empty() {
            return;
        }
        input.update(cx, |i, cx| i.set_text("", cx));
        self.update_filters(cx, |f| {
            if !f.blocked_phrases.iter().any(|p| p.eq_ignore_ascii_case(&phrase)) {
                f.blocked_phrases.push(phrase);
            }
        });
    }

    fn nav_item(&self, tab: Tab, side: bool, cx: &mut Context<Self>) -> AnyElement {
        let active = self.tab == tab;
        div()
            .id(SharedString::from(format!("settings-tab-{}", tab.label())))
            .flex()
            .flex_none()
            .items_center()
            .gap_2p5()
            .h(px(34.))
            .px_3()
            .rounded(theme::radius_sm())
            .cursor_pointer()
            .border(theme::border_px())
            .map(|d| {
                if active {
                    d.bg(theme::surface_2()).border_color(theme::border())
                } else {
                    d.border_color(gpui::transparent_black()).hover(|s| s.bg(theme::hover()))
                }
            })
            .text_color(if active { theme::text() } else { theme::text_muted() })
            .child(widgets::icon(tab.icon()).size_4())
            .child(widgets::display_text(tab.label(), 10.))
            .when(side, |d| d.w_full())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tab = tab;
                cx.notify();
            }))
            .into_any_element()
    }
}

#[derive(Clone, Copy)]
struct Rows {
    stacked: bool,
}

impl Rows {
    fn row(&self, label: impl Into<SharedString>, description: impl Into<SharedString>, control: impl IntoElement) -> AnyElement {
        let description: SharedString = description.into();
        let text = div()
            .flex()
            .flex_col()
            .gap_0p5()
            .flex_1()
            .min_w_0()
            .child(div().text_sm().text_color(theme::text()).child(label.into()))
            .when(!description.is_empty(), |d| {
                d.child(div().text_xs().line_height(px(16.)).text_color(theme::text_dim()).child(description))
            });
        let row = div().px_4().py_3();
        if self.stacked {
            row.flex().flex_col().gap_2().child(text).child(div().flex().child(control)).into_any_element()
        } else {
            row.flex().items_center().gap_6().child(text).child(div().flex_none().child(control)).into_any_element()
        }
    }

    fn block(&self, content: impl IntoElement) -> AnyElement {
        div().px_4().py_3().child(content).into_any_element()
    }
}

fn group(title: &str, rows: Vec<AnyElement>) -> AnyElement {
    let rule = theme::border().opacity(0.3);
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(widgets::label_text(title.to_string(), 11.).text_color(theme::text_muted()))
        .child(
            widgets::panel()
                .flex()
                .flex_col()
                .children(rows.into_iter().enumerate().map(|(i, r)| div().when(i > 0, |d| d.border_t(theme::border_px()).border_color(rule)).child(r))),
        )
        .into_any_element()
}

fn plain_group(title: &str, content: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(widgets::label_text(title.to_string(), 11.).text_color(theme::text_muted()))
        .child(content)
        .into_any_element()
}

fn note(text: impl Into<SharedString>) -> AnyElement {
    div().text_sm().text_color(theme::text_dim()).child(text.into()).into_any_element()
}

fn setter<V: 'static>(
    app: &Entity<AppState>,
    body: impl Fn(&mut Settings, V) + 'static,
) -> impl Fn(V, &mut Window, &mut gpui::App) + 'static {
    let app = app.clone();
    move |v, _: &mut Window, cx: &mut gpui::App| app.update(cx, |st, cx| st.update_settings(cx, |s: &mut Settings| body(s, v)))
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vw = f32::from(window.viewport_size().width);
        let modal_w = (vw * if vw < theme::breakpoint::WIDE { 0.94 } else { 0.8 }).min(1180.);
        let side = modal_w >= theme::breakpoint::WIDE;
        let content_w = (modal_w - if side { SIDE_NAV_W } else { 0. } - 64.).min(CONTENT_MAX_W);
        let r = Rows { stacked: content_w < theme::breakpoint::COMPACT };

        let s = self.app_state.read(cx).settings.clone();

        let groups: Vec<AnyElement> = match self.tab {
            Tab::Appearance => self.render_appearance(r, &s),
            Tab::Account => self.render_account(r, cx),
            Tab::Chat => self.render_chat(r, &s),
            Tab::Emotes => self.render_emotes(r, &s),
            Tab::Badges => self.render_badges(r, &s),
            Tab::Filters => self.render_filters(r, &s, window, cx),
            Tab::Player => self.render_player(r, &s, window, cx),
            Tab::Notifications => self.render_notifications(r, &s),
            Tab::Users => self.render_users(r, &s, cx),
        };

        let tab = self.tab;
        let nav_items: Vec<AnyElement> = Tab::ALL.iter().map(|t| self.nav_item(*t, side, cx)).collect();
        let nav = if side {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(SIDE_NAV_W))
                .h_full()
                .gap_1()
                .p_3()
                .pt_5()
                .bg(theme::surface())
                .border_r(theme::border_px())
                .border_color(theme::border())
                .child(div().px_2().pb_3().child(widgets::display_text("Settings", 16.).text_color(theme::text())))
                .children(nav_items)
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_2()
                .pt_4()
                .bg(theme::surface())
                .border_b(theme::border_px())
                .border_color(theme::border())
                .child(div().px_4().pr_12().child(widgets::display_text("Settings", 16.).text_color(theme::text())))
                .child(div().id("settings-tabs").flex().gap_1().px_3().pb_2().overflow_x_scroll().children(nav_items))
                .into_any_element()
        };

        let content = div()
            .id("settings-content")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .max_w(px(CONTENT_MAX_W + 64.))
                    .flex()
                    .flex_col()
                    .gap_6()
                    .px_8()
                    .py_6()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .pr_10()
                            .child(widgets::display_text(tab.label(), 18.).text_color(theme::text()))
                            .child(div().text_sm().text_color(theme::text_muted()).child(tab.blurb())),
                    )
                    .children(groups)
                    .child(
                        widgets::mono(11.)
                            .pt_2()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .text_color(theme::text_dim())
                            .child(crate::updates::version_line().to_lowercase())
                            .child(format!("config · {}", crate::storage::config_dir().display()))
                            .children(crate::logging::dir().map(|logs| {
                                div()
                                    .id("open-logs")
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(theme::text()))
                                    .child(format!("logs · {} (open)", logs.display()))
                                    .on_click(move |_, _, cx| cx.open_with_system(&logs))
                            })),
                    ),
            );

        div()
            .size_full()
            .flex()
            .when(!side, |d| d.flex_col())
            .child(nav)
            .child(content)
    }
}
