use gpui::{
    AnyElement, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Window, div,
    prelude::*, px,
};

use crate::settings::{BADGE_GROUPS, Settings};
use crate::state::{AppState, LoginState};
use crate::theme;
use crate::widgets::input::{InputEvent, TextInput, text_field};
use crate::widgets::{self, ButtonStyle, Select, Slider, button, toggle};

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

const SIDE_NAV_MIN: f32 = 760.;
const SIDE_NAV_W: f32 = 210.;
const ROW_STACK_BELOW: f32 = 480.;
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
            .border_1()
            .map(|d| if active { d.bg(theme::surface_2()).border_color(theme::border()) } else { d.border_color(gpui::transparent_black()).hover(|s| s.bg(theme::hover())) })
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
                .children(rows.into_iter().enumerate().map(|(i, r)| div().when(i > 0, |d| d.border_t_1().border_color(rule)).child(r))),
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

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let modal_w = (f32::from(window.viewport_size().width) * 0.8).min(1180.);
        let side = modal_w >= SIDE_NAV_MIN;
        let content_w = (modal_w - if side { SIDE_NAV_W } else { 0. } - 64.).min(CONTENT_MAX_W);
        let r = Rows { stacked: content_w < ROW_STACK_BELOW };

        let state = self.app_state.read(cx);
        let s = state.settings.clone();
        let app = self.app_state.clone();
        macro_rules! setter {
            ($body:expr) => {{
                let app = app.clone();
                move |v, _: &mut Window, cx: &mut gpui::App| app.update(cx, |st, cx| st.update_settings(cx, |s: &mut Settings| ($body)(s, v)))
            }};
        }

        let groups: Vec<AnyElement> = match self.tab {
            Tab::Appearance => {
                let theme_key: &'static str = crate::theme::THEMES[0].id;
                let current_mode = s.appearance.mode_for(theme_key);
                let cards = div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .children(crate::theme::ColorMode::ALL.iter().map(|mode| {
                        let app = app.clone();
                        let mode = *mode;
                        widgets::color_mode_card(theme_key, mode, current_mode == mode, move |_, _, cx| {
                            app.update(cx, |st, cx| st.update_settings(cx, |s| {
                                s.appearance.theme = theme_key.to_string();
                                s.appearance.theme_modes.insert(theme_key.to_string(), mode.id().to_string());
                            }))
                        })
                    }));
                let modes = div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(cards)
                    .child(note("Washi is the paper; night is the ink; OLED goes true black."))
                    .into_any_element();
                vec![
                    plain_group("Color mode", modes),
                    group("Layout", vec![
                        r.row("Show the sidebar", "The strip of channels down the left side; off hides it on every page", toggle("sidebar-shown", !s.layout.sidebar_hidden, setter!(|s: &mut Settings, v: bool| s.layout.sidebar_hidden = !v))),
                    ]),
                ]
            }

            Tab::Account => {
                let login = state.login.clone();
                let me = state.me.clone();
                let mut rows = Vec::new();
                match &login {
                    LoginState::LoggedIn => {
                        rows.push(r.block(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .when_some(me.clone(), |d, me| {
                                    d.child(widgets::avatar(me.profile_image_url, px(40.)))
                                        .child(div().flex_1().min_w_0().text_sm().text_color(theme::text()).child(format!("Logged in as {}", me.display_name)))
                                })
                                .child(div().flex_1())
                                .child(button("logout", "Log out", ButtonStyle::Secondary, {
                                    let app = app.clone();
                                    move |_, _, cx| app.update(cx, |s, cx| s.logout(cx))
                                })),
                        ));
                        let needs_scope = app.read(cx).helix.as_ref().is_some_and(|h| !h.can_send_chat());
                        if needs_scope {
                            rows.push(r.block(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_3()
                                    .p_3()
                                    .rounded(theme::radius_sm())
                                    .bg(theme::marker())
                                    .text_sm()
                                    .text_color(theme::on_marker())
                                    .child(div().flex_1().min_w(px(220.)).child("Reconnect your account to send chat messages reliably (Other Place now uses Twitch's chat API, which needs one more permission)."))
                                    .child(button("relogin", "Reconnect", ButtonStyle::Secondary, {
                                        let app = app.clone();
                                        move |_, _, cx| {
                                            app.update(cx, |s, cx| {
                                                s.logout(cx);
                                                s.start_login(cx);
                                            })
                                        }
                                    })),
                            ));
                        }
                    }
                    _ => {
                        rows.push(r.block(div().text_sm().text_color(theme::text_muted()).child(
                            "Log in to see who you follow, use your emotes and send chat messages.",
                        )));
                        rows.push(r.block(match &login {
                            LoginState::AwaitingCode(code) => {
                                let uri = code.verification_uri.clone();
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .p_3()
                                    .rounded(theme::radius_sm())
                                    .bg(theme::accent_soft())
                                    .child(div().text_sm().text_color(theme::text()).child("Enter this code on Twitch to finish logging in:"))
                                    .child(div().flex().child(widgets::lcd(code.user_code.clone()).text_size(px(30.)).h(px(48.)).px_4()))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap_2()
                                            .child(button("open-verify", "Open twitch.tv/activate", ButtonStyle::Primary, move |_, _, cx| cx.open_url(&uri)))
                                            .child(button("cancel-login", "Cancel", ButtonStyle::Secondary, {
                                                let app = app.clone();
                                                move |_, _, cx| app.update(cx, |s, cx| s.cancel_login(cx))
                                            })),
                                    )
                                    .into_any_element()
                            }
                            LoginState::Validating => div().text_sm().text_color(theme::text_muted()).child("Contacting Twitch…").into_any_element(),
                            other => div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_3()
                                .child(button("login", "Log in with Twitch", ButtonStyle::Primary, {
                                    let app = app.clone();
                                    move |_, _, cx| app.update(cx, |s, cx| s.start_login(cx))
                                }))
                                .when_some(
                                    match other {
                                        LoginState::Error(e) => Some(e.clone()),
                                        _ => None,
                                    },
                                    |d, e| d.child(div().text_sm().text_color(theme::ink(theme::danger())).child(e)),
                                )
                                .into_any_element(),
                        }));
                    }
                }
                rows.push(r.block(note(crate::secrets::place_note())));
                vec![group("Twitch account", rows)]
            }

            Tab::Chat => {
                let mut font_options: Vec<(SharedString, SharedString)> = vec![("".into(), "Default".into())];
                font_options.extend(self.fonts.iter().map(|f| (f.clone(), f.clone())));
                vec![
                    group("Text", vec![
                        r.row("Font", "Font used for chat messages", Select::new("font", font_options, s.chat.font_family.clone(), setter!(|s: &mut Settings, v: SharedString| s.chat.font_family = v.to_string())).width(px(240.)).preview_fonts()),
                        r.row(format!("Font size — {:.0}px", s.chat.font_size), "", Slider::new("font-size", s.chat.font_size, 10.0, 24.0, setter!(|s: &mut Settings, v: f32| s.chat.font_size = v)).step(1.0).width(px(240.))),
                        r.row(format!("Emote size — {:.0}%", s.chat.emote_scale * 100.0), "Relative to their normal 28px height", Slider::new("emote-scale", s.chat.emote_scale, 0.5, 3.0, setter!(|s: &mut Settings, v: f32| s.chat.emote_scale = v)).step(0.05).width(px(240.))),
                    ]),
                    group("Messages", vec![
                        r.row("Show timestamps", "", toggle("ts", s.chat.show_timestamps, setter!(|s: &mut Settings, v: bool| s.chat.show_timestamps = v))),
                        r.row("24-hour timestamps", "", toggle("ts24", s.chat.timestamp_24h, setter!(|s: &mut Settings, v: bool| s.chat.timestamp_24h = v))),
                        r.row("Alternate row background", "", toggle("alt", s.chat.alternate_background, setter!(|s: &mut Settings, v: bool| s.chat.alternate_background = v))),
                        r.row("Highlight mentions", "Messages mentioning you are highlighted", toggle("mentions", s.chat.highlight_mentions, setter!(|s: &mut Settings, v: bool| s.chat.highlight_mentions = v))),
                        r.row("Show deleted messages", "Otherwise replaced with <message deleted>", toggle("deleted", s.chat.show_deleted_messages, setter!(|s: &mut Settings, v: bool| s.chat.show_deleted_messages = v))),
                    ]),
                    group("Loading and tabs", vec![
                        r.row("Load recent messages", "Fetch chat history when joining (recent-messages.robotty.de)", toggle("recent", s.chat.load_recent_messages, setter!(|s: &mut Settings, v: bool| s.chat.load_recent_messages = v))),
                        r.row(format!("Message limit — {}", s.chat.max_messages), "Older messages are removed while you are scrolled to the bottom", Slider::new("limit", s.chat.max_messages as f32, 100.0, 5000.0, setter!(|s: &mut Settings, v: f32| s.chat.max_messages = v as usize)).step(100.0).width(px(240.))),
                        r.row("Chat follows the stream tab", "Switching stream tabs above the player switches the pinned chat tab to that stream", toggle("follow-tab", s.chat.follow_watch_tab, setter!(|s: &mut Settings, v: bool| s.chat.follow_watch_tab = v))),
                        r.row("Chat follows the stream you listen to", "Side by side: the pinned chat tab switches to the stream you click (the one with the sound)", toggle("follow-focus", s.chat.follow_focused_stream, setter!(|s: &mut Settings, v: bool| s.chat.follow_focused_stream = v))),
                        r.row("Combine side-by-side chats", "Side by side: the pinned chat tab shows every stream's chat in one, each line marked with its channel (also the chat button under the video)", toggle("combine-multi", s.chat.combine_multistream_chat, setter!(|s: &mut Settings, v: bool| s.chat.combine_multistream_chat = v))),
                        r.row("Reuse open chat tabs", "When you watch a channel that already has its own tab, the pinned tab shows that chat instead of loading it again", toggle("reuse-chats", s.chat.reuse_open_chats, setter!(|s: &mut Settings, v: bool| s.chat.reuse_open_chats = v))),
                    ]),
                ]
            }

            Tab::Emotes => vec![
                group("Providers", vec![
                    r.row("7TV emotes", "", toggle("7tv", s.chat.seventv_emotes, setter!(|s: &mut Settings, v: bool| s.chat.seventv_emotes = v))),
                    r.row("Show unlisted 7TV emotes", "7TV emotes that aren't approved for public listing (hidden by default)", toggle("unlisted-7tv", s.chat.show_unlisted_7tv, setter!(|s: &mut Settings, v: bool| s.chat.show_unlisted_7tv = v))),
                    r.row("BetterTTV emotes", "", toggle("bttv", s.chat.bttv_emotes, setter!(|s: &mut Settings, v: bool| s.chat.bttv_emotes = v))),
                    r.row("FrankerFaceZ emotes", "", toggle("ffz", s.chat.ffz_emotes, setter!(|s: &mut Settings, v: bool| s.chat.ffz_emotes = v))),
                    r.row("Animate emotes", "Show GIF/WebP animations (turn off to save CPU)", toggle("anim", s.chat.animated_emotes, setter!(|s: &mut Settings, v: bool| s.chat.animated_emotes = v))),
                ]),
                group("Suggestions while typing", vec![
                    r.row("Emote suggestions", "Shows matching emotes above the message box (Tab to complete, ↑/↓ to choose)", toggle("autocomplete", s.chat.autocomplete, setter!(|s: &mut Settings, v: bool| s.chat.autocomplete = v))),
                    r.row("Favorite emotes first", "Emotes you favorited in the emote picker (right-click an emote) come first", toggle("fav-first", s.chat.autocomplete_favorites_first, setter!(|s: &mut Settings, v: bool| s.chat.autocomplete_favorites_first = v))),
                    r.row(format!("Suggest after — {} characters", s.chat.autocomplete_min_chars), "", Slider::new("ac-min", s.chat.autocomplete_min_chars as f32, 1.0, 5.0, setter!(|s: &mut Settings, v: f32| s.chat.autocomplete_min_chars = v as usize)).step(1.0).width(px(240.))),
                ]),
            ],

            Tab::Badges => {
                let hidden = s.chat.hidden_badges.clone();
                let on_all = s.chat.show_badges;
                let kinds = BADGE_GROUPS
                    .iter()
                    .map(|g| {
                        let on = !hidden.contains(g.key);
                        let key = g.key.to_string();
                        let app = app.clone();
                        let row = r.row(g.label, g.description, toggle(SharedString::from(format!("badge-{}", g.key)), on, move |v, _, cx| {
                            let key = key.clone();
                            app.update(cx, |st, cx| {
                                st.update_settings(cx, |s| {
                                    if v {
                                        s.chat.hidden_badges.remove(&key);
                                    } else {
                                        s.chat.hidden_badges.insert(key);
                                    }
                                })
                            })
                        }));
                        div().when(!on_all, |d| d.opacity(0.5)).child(row).into_any_element()
                    })
                    .collect();
                vec![
                    group("All badges", vec![r.row("Show badges", "Master switch for every badge below", toggle("badges", on_all, setter!(|s: &mut Settings, v: bool| s.chat.show_badges = v)))]),
                    group("Kinds", kinds),
                ]
            }

            Tab::Filters => {
                let filters = s.chat.filters.clone();
                let phrases = div().flex().flex_wrap().gap_2().children(filters.blocked_phrases.iter().enumerate().map(|(i, p)| {
                    let (app, p2) = (app.clone(), p.clone());
                    div()
                        .id(SharedString::from(format!("phrase-{i}")))
                        .flex()
                        .items_center()
                        .gap_1()
                        .pl_2()
                        .pr_1()
                        .py_0p5()
                        .rounded(theme::radius_sm())
                        .bg(theme::surface_2())
                        .border_1()
                        .border_color(theme::border())
                        .text_sm()
                        .text_color(theme::text())
                        .child(p.clone())
                        .child(
                            div()
                                .id("x")
                                .cursor_pointer()
                                .child(widgets::icon("x").size_3().text_color(theme::text_muted()))
                                .on_click(move |_, _, cx| {
                                    let p2 = p2.clone();
                                    app.update(cx, |s, cx| s.update_settings(cx, |st| st.chat.filters.blocked_phrases.retain(|x| *x != p2)));
                                }),
                        )
                }));
                let add = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(text_field(&self.phrase_input, window, cx).w(px(220.)).h(px(30.)).px_2())
                    .child(button("add-phrase", "Add", ButtonStyle::Secondary, cx.listener(|this, _, _, cx| {
                        let input = this.phrase_input.clone();
                        this.add_phrase(input, cx);
                    })));
                let mut hidden_rows = vec![r.row("Hide a phrase", "Messages containing any of these (case-insensitive) are hidden", add)];
                if !filters.blocked_phrases.is_empty() {
                    hidden_rows.push(r.block(phrases));
                }
                let sound_opts = crate::sound::choices();
                vec![
                    group("Hidden phrases", hidden_rows),
                    group("Chat sounds", vec![
                        r.row("Mention sound", "When someone mentions your name", Select::new("mention-sound", sound_opts.clone(), crate::sound::resolve(&s.chat.mention_sound), setter!(|s: &mut Settings, v: SharedString| {
                            crate::sound::play(&v);
                            s.chat.mention_sound = v.to_string()
                        })).width(px(200.))),
                        r.row("First-time chatter alerts", "In channels you moderate: highlight someone's first message and play a sound", toggle("first-alert", s.chat.first_chatter_alert, setter!(|s: &mut Settings, v: bool| s.chat.first_chatter_alert = v))),
                        r.row("First-time chatter sound", "", Select::new("first-sound", sound_opts, crate::sound::resolve(&s.chat.first_chatter_sound), setter!(|s: &mut Settings, v: SharedString| {
                            crate::sound::play(&v);
                            s.chat.first_chatter_sound = v.to_string()
                        })).width(px(200.))),
                    ]),
                ]
            }

            Tab::Player => {
                let quality_opts: Vec<(SharedString, SharedString)> = ["", "1440p60", "1440p", "1080p60", "1080p", "936p60", "720p60", "720p", "480p", "360p", "160p", "audio_only"]
                    .iter()
                    .map(|q| (SharedString::from(*q), SharedString::from(if q.is_empty() { "Best available" } else { q })))
                    .collect();
                vec![
                    group("Playback", vec![
                        r.row("Block ads", "Swaps to ad-free backup streams during ads and strips ad segments", toggle("adblock", s.player.adblock, setter!(|s: &mut Settings, v: bool| s.player.adblock = v))),
                        r.block(note("Ads are how a lot of streamers get paid. If you can, subscribing to a channel takes its ads away and pays the streamer directly, and Twitch Turbo takes ads away everywhere.")),
                        r.row("Low latency", "Use Twitch's prefetch segments for lower delay", toggle("lowlat", s.player.low_latency, setter!(|s: &mut Settings, v: bool| s.player.low_latency = v))),
                        r.row("Default quality", "", Select::new("default-quality", quality_opts, s.player.quality.clone().unwrap_or_default(), setter!(|s: &mut Settings, v: SharedString| {
                            s.player.quality = if v.is_empty() { None } else { Some(v.to_string()) }
                        })).width(px(200.))),
                        r.row("Volume normalization", "Evens out loudness between streams and within a stream", Select::new(
                            "normalize",
                            vec![("off".into(), "Off".into()), ("light".into(), "Light".into()), ("strong".into(), "Strong".into())],
                            s.player.normalize.clone(),
                            setter!(|s: &mut Settings, v: SharedString| s.player.normalize = v.to_string()),
                        ).width(px(200.))),
                        r.row("TV channel-change sound", "An old set's dial clicking round and a soft thump as the picture lands when TV mode changes channel, at the player's volume (silent while muted)", toggle("tv-static-sound", s.player.tv_static_sound, setter!(|s: &mut Settings, v: bool| s.player.tv_static_sound = v))),
                    ]),
                    group("Chat over the video", vec![
                        r.row("On by default in theater mode", "Theater mode starts with chat as a movable, see-through box on the video (toggle with the chat button or C)", toggle("overlay-theater", s.layout.overlay_chat_theater, setter!(|s: &mut Settings, v: bool| s.layout.overlay_chat_theater = v))),
                        r.row("On by default in fullscreen", "Fullscreen starts with the chat box shown", toggle("overlay-fullscreen", s.layout.overlay_chat_fullscreen, setter!(|s: &mut Settings, v: bool| s.layout.overlay_chat_fullscreen = v))),
                        r.row(format!("Background — {}%", (s.layout.overlay_opacity * 100.0).round()), "", Slider::new("overlay-opacity-setting", s.layout.overlay_opacity, 0.05, 1.0, setter!(|s: &mut Settings, v: f32| s.layout.overlay_opacity = v)).step(0.05).width(px(200.))),
                    ]),
                    group("Advanced", vec![
                        r.row("Show stats overlay", "", toggle("stats", s.player.show_stats, setter!(|s: &mut Settings, v: bool| s.player.show_stats = v))),
                        r.row("Twitch web token", "Twitch only serves 1440p and sub-only VODs to logged-in players. Paste the auth-token cookie from twitch.tv; it is only sent to Twitch when requesting streams", text_field(&self.web_token, window, cx).w(px(240.))),
                    ]),
                ]
            }

            Tab::Notifications => {
                let channels: Vec<(String, crate::settings::ChannelNotify)> = s.notifications.channels.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                let channel_rows: Vec<AnyElement> = if channels.is_empty() {
                    vec![r.block(note("No channels yet. Use the bell on a channel (watch page, profile or Following) to turn notifications on."))]
                } else {
                    channels
                        .into_iter()
                        .enumerate()
                        .map(|(i, (login, c))| {
                            let (l1, l2, l3) = (login.clone(), login.clone(), login.clone());
                            let switch = |label: &'static str, t: gpui::Stateful<gpui::Div>| {
                                div().flex().items_center().gap_2().child(div().text_xs().text_color(theme::text_muted()).child(label)).child(t)
                            };
                            let name = widgets::fit_name("notify-name", if c.name.is_empty() { login.clone() } else { c.name.clone() }).flex_1().min_w_0().text_sm().text_color(theme::text());
                            let controls = div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap_5()
                                .child(switch("Live", toggle(SharedString::from(format!("nl-{i}")), c.live, setter!(|s: &mut Settings, v: bool| {
                                    if let Some(c) = s.notifications.channels.get_mut(&l1) {
                                        c.live = v;
                                    }
                                }))))
                                .child(switch("Game changes", toggle(SharedString::from(format!("ng-{i}")), c.game_changes, setter!(|s: &mut Settings, v: bool| {
                                    if let Some(c) = s.notifications.channels.get_mut(&l2) {
                                        c.game_changes = v;
                                    }
                                }))))
                                .child(widgets::icon_button(SharedString::from(format!("nx-{i}")), "x", {
                                    let app = app.clone();
                                    move |_, _, cx| {
                                        let l = l3.clone();
                                        app.update(cx, |st, cx| st.update_settings(cx, |s| {
                                            s.notifications.channels.remove(&l);
                                        }))
                                    }
                                }));
                            let line = div().flex().gap_5();
                            r.block(if r.stacked { line.flex_col().gap_2() } else { line.items_center() }.child(name).child(controls))
                        })
                        .collect()
                };
                let mut groups = vec![
                    group("Delivery", vec![
                        r.row(crate::notify::system_label(), crate::notify::system_note(), toggle("notify-system", s.notifications.system, setter!(|s: &mut Settings, v: bool| s.notifications.system = v))),
                        r.row("Sound", crate::sound::source_note(), Select::new("notify-sound", crate::sound::choices(), crate::sound::resolve(&s.notifications.sound), setter!(|s: &mut Settings, v: SharedString| {
                            crate::sound::play(&v);
                            s.notifications.sound = v.to_string()
                        })).width(px(200.))),
                    ]),
                    group("Channels", channel_rows),
                ];
                if cfg!(target_os = "macos") {
                    groups.push(group("When the window is closed", vec![
                        r.row("Keep running in the menu bar", "Closing the window leaves Other Place in the menu bar, checking for alerts and nothing else: no video, chat or pictures. Open it again or quit from there", toggle("menu-bar", s.notifications.menu_bar, setter!(|s: &mut Settings, v: bool| s.notifications.menu_bar = v))),
                    ]));
                }
                let update_note = if crate::updates::installs() {
                    "Asks GitHub for a newer build at launch and every hour, puts it in place and offers a restart into it. Nothing about you is sent"
                } else {
                    "Asks GitHub for the latest version at launch and twice a day, and says when a new one is out. Nothing about you is sent"
                };
                groups.push(group("Updates", vec![
                    r.row("Check for updates", update_note, toggle("check-updates", s.notifications.check_updates, setter!(|s: &mut Settings, v: bool| s.notifications.check_updates = v))),
                ]));
                groups
            }

            Tab::Users => {
                let marks: Vec<_> = {
                    let mut m: Vec<_> = state.marks.users.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                    m.sort_by_key(|(_, v)| v.display_name.to_lowercase());
                    m
                };
                let mark_rows: Vec<AnyElement> = if marks.is_empty() {
                    vec![r.block(note("Click a name in chat to mark users as Friend / Known / Watch or to add notes."))]
                } else {
                    marks
                        .into_iter()
                        .enumerate()
                        .map(|(i, (key, m))| {
                            let app = app.clone();
                            r.block(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex_none()
                                            .px_1()
                                            .rounded(theme::radius_sm())
                                            .border_1()
                                            .border_color(m.tag.map(theme::tag_color).unwrap_or(theme::border()))
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(theme::text())
                                            .child(m.display_name.clone()),
                                    )
                                    .when_some(m.tag, |d, t| d.child(div().flex_none().text_xs().text_color(theme::ink(theme::tag_color(t))).child(t.label())))
                                    .child(widgets::fit_text("note", m.note.clone(), 1).flex_1().min_w_0().text_sm().text_color(theme::text_muted()))
                                    .child(widgets::icon_button(("remove-mark", i), "trash", move |_, _, cx| {
                                        let key = key.clone();
                                        app.update(cx, |s, cx| s.remove_mark(&key, cx))
                                    })),
                            )
                        })
                        .collect()
                };
                vec![
                    group("How their messages stand out (combine any)", vec![
                        r.row("Tint the message", "Background in the mark's color", toggle("mark-tint", s.chat.mark_style.tint, setter!(|s: &mut Settings, v: bool| s.chat.mark_style.tint = v))),
                        r.row("Stripe on the left", "", toggle("mark-stripe", s.chat.mark_style.stripe, setter!(|s: &mut Settings, v: bool| s.chat.mark_style.stripe = v))),
                        r.row("Label before the name", "FRIEND / KNOWN / WATCH", toggle("mark-label", s.chat.mark_style.label, setter!(|s: &mut Settings, v: bool| s.chat.mark_style.label = v))),
                        r.row("Name in the mark's color", "", toggle("mark-name-color", s.chat.mark_style.name_color, setter!(|s: &mut Settings, v: bool| s.chat.mark_style.name_color = v))),
                        r.row("Outline around the name", "", toggle("mark-border", s.chat.mark_style.name_border, setter!(|s: &mut Settings, v: bool| s.chat.mark_style.name_border = v))),
                    ]),
                    group("Marked users", mark_rows),
                ]
            }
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
                .border_r(px(theme::border_w()))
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
                .border_b(px(theme::border_w()))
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
                        div()
                            .pt_2()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .font_family(theme::mono_font())
                            .text_size(px(11.))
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
