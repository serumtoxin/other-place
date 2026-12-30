use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window, div,
    prelude::*, px,
};

use super::{Rows, SettingsPage, group, note, plain_group, setter};
use crate::settings::Settings;
use crate::state::LoginState;
use crate::theme;
use crate::widgets::input::text_field;
use crate::widgets::{self, ButtonStyle, Select, Slider, button, toggle};

impl SettingsPage {
    pub(super) fn render_appearance(&self, r: Rows, s: &Settings) -> Vec<AnyElement> {
        let app = self.app_state.clone();
        let theme_key = crate::theme::known_id(&s.appearance.theme).to_string();
        let current_mode = s.appearance.mode_for(&theme_key);
        let cards = div()
            .flex()
            .flex_wrap()
            .gap_3()
            .children(crate::theme::ColorMode::ALL.iter().map(|mode| {
                let app = app.clone();
                let mode = *mode;
                let card_theme = theme_key.clone();
                let click_theme = theme_key.clone();
                widgets::color_mode_card(&card_theme, mode, current_mode == mode, move |_, _, cx| {
                    app.update(cx, |st, cx| {
                        st.update_settings(cx, |s| {
                            s.appearance.theme_modes.insert(click_theme.clone(), mode.id().to_string());
                        })
                    })
                })
            }));
        let palettes = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(crate::theme::THEMES.iter().map(|theme| {
                let app = app.clone();
                widgets::palette_card(theme.id, theme.name, theme_key == theme.id, move |_, _, cx| {
                    app.update(cx, |st, cx| {
                        st.update_settings(cx, |s| {
                            if s.appearance.theme == theme.id {
                                return;
                            }
                            let mode = s.appearance.mode_for(&s.appearance.theme).id().to_string();
                            s.appearance.theme = theme.id.to_string();
                            s.appearance.theme_modes.entry(theme.id.to_string()).or_insert(mode);
                        })
                    })
                })
            }));
        let modes = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(cards)
            .child(note("Each palette has a light, a dark and an OLED version; OLED goes true black."))
            .into_any_element();
        let palette_picker = div().flex().flex_col().gap_3().child(palettes).into_any_element();
        vec![
            plain_group("Color mode", modes),
            plain_group("Palette", palette_picker),
            group(
                "Layout",
                vec![
                    r.row(
                        "Show the sidebar",
                        "The strip of channels down the left side; off hides it on every page",
                        toggle("sidebar-shown", !s.layout.sidebar_hidden, setter(&app, |s, v: bool| s.layout.sidebar_hidden = !v)),
                    ),
                    r.row(
                        "Chat position",
                        "Put chat on the side or below the video — vertical works well on half a screen or a portrait monitor (press V to flip)",
                        Select::new(
                            "chat-position",
                            vec![
                                ("side".into(), "On the side".into()),
                                ("bottom".into(), "Below (vertical)".into()),
                                ("auto".into(), "Automatic (below when narrow)".into()),
                            ],
                            s.layout.chat_position.as_str(),
                            setter(&app, |s, v: SharedString| {
                                s.layout.chat_position = crate::settings::ChatPosition::from_str(&v);
                            }),
                        )
                        .width(px(230.)),
                    ),
                ],
            ),
        ]
    }

    pub(super) fn render_account(&self, r: Rows, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let state = self.app_state.read(cx);
        let login = state.login.clone();
        let me = state.me.clone();
        let app = self.app_state.clone();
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
                            .text_sm()
                            .text_color(theme::text())
                            .child(div().flex_1().min_w(px(220.)).child(
                                "Reconnect your account to send chat messages reliably (Other Place now uses Twitch's chat API, which needs one more permission).",
                            ))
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
                rows.push(r.block(
                    div()
                        .text_sm()
                        .text_color(theme::text_muted())
                        .child("Log in to see who you follow, search channels and categories, use your emotes and send chat messages."),
                ));
                rows.push(r.block(match &login {
                    LoginState::AwaitingCode(code) => {
                        let uri = code.verification_uri.clone();
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(div().text_sm().text_color(theme::text()).child("Enter this code on Twitch to finish logging in:"))
                            .child(div().flex().child(widgets::lcd(code.user_code.clone()).text_size(px(30.)).h(px(48.)).px_4()))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(button("open-verify", "Open twitch.tv/activate", ButtonStyle::Primary, move |_, _, cx| {
                                        cx.open_url(&uri)
                                    }))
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

    pub(super) fn render_player(&self, r: Rows, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let app = self.app_state.clone();
        let quality_opts: Vec<(SharedString, SharedString)> =
            ["", "1440p60", "1440p", "1080p60", "1080p", "936p60", "720p60", "720p", "480p", "360p", "160p", "audio_only"]
                .iter()
                .map(|q| (SharedString::from(*q), SharedString::from(if q.is_empty() { "Best available" } else { q })))
                .collect();
        vec![
            group(
                "Playback",
                vec![
                    r.row(
                        "Block ads",
                        "Swaps to ad-free backup streams during ads and strips ad segments",
                        toggle("adblock", s.player.adblock, setter(&app, |s, v: bool| s.player.adblock = v)),
                    ),
                    r.block(note(
                        "Ads are how a lot of streamers get paid. If you can, subscribing to a channel takes its ads away and pays the streamer directly, and Twitch Turbo takes ads away everywhere.",
                    )),
                    r.row(
                        "Low latency",
                        "Use Twitch's prefetch segments for lower delay",
                        toggle("lowlat", s.player.low_latency, setter(&app, |s, v: bool| s.player.low_latency = v)),
                    ),
                    r.row(
                        "Default quality",
                        "",
                        Select::new(
                            "default-quality",
                            quality_opts,
                            s.player.quality.clone().unwrap_or_default(),
                            setter(&app, |s, v: SharedString| {
                                s.player.quality = if v.is_empty() { None } else { Some(v.to_string()) }
                            }),
                        )
                        .width(px(200.)),
                    ),
                    r.row(
                        "Volume normalization",
                        "Evens out loudness between streams and within a stream",
                        Select::new(
                            "normalize",
                            vec![("off".into(), "Off".into()), ("light".into(), "Light".into()), ("strong".into(), "Strong".into())],
                            s.player.normalize.clone(),
                            setter(&app, |s, v: SharedString| s.player.normalize = v.to_string()),
                        )
                        .width(px(200.)),
                    ),
                    r.row(
                        "TV channel-change sound",
                        "An old set's dial clicking round and a soft thump as the picture lands when TV mode changes channel, at the player's volume (silent while muted)",
                        toggle("tv-static-sound", s.player.tv_static_sound, setter(&app, |s, v: bool| s.player.tv_static_sound = v)),
                    ),
                ],
            ),
            group(
                "Chat over the video",
                vec![
                    r.row(
                        "On by default in theater mode",
                        "Theater mode starts with chat as a movable, see-through box on the video (toggle with the chat button or C)",
                        toggle(
                            "overlay-theater",
                            s.layout.overlay_chat_theater,
                            setter(&app, |s, v: bool| s.layout.overlay_chat_theater = v),
                        ),
                    ),
                    r.row(
                        "On by default in fullscreen",
                        "Fullscreen starts with the chat box shown",
                        toggle(
                            "overlay-fullscreen",
                            s.layout.overlay_chat_fullscreen,
                            setter(&app, |s, v: bool| s.layout.overlay_chat_fullscreen = v),
                        ),
                    ),
                    r.row(
                        format!("Background — {}%", (s.layout.overlay_opacity * 100.0).round()),
                        "",
                        Slider::new(
                            "overlay-opacity-setting",
                            s.layout.overlay_opacity,
                            0.05,
                            1.0,
                            setter(&app, |s, v: f32| s.layout.overlay_opacity = v),
                        )
                        .step(0.05)
                        .width(px(200.)),
                    ),
                ],
            ),
            group(
                "Advanced",
                vec![
                    r.row("Show stats overlay", "", toggle("stats", s.player.show_stats, setter(&app, |s, v: bool| s.player.show_stats = v))),
                    r.row(
                        "Twitch web token",
                        "Twitch only serves 1440p and sub-only VODs to logged-in players. Paste the auth-token cookie from twitch.tv; it is only sent to Twitch when requesting streams",
                        text_field(&self.web_token, window, cx).w(px(240.)),
                    ),
                ],
            ),
        ]
    }
}
