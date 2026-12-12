use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};

use super::{Rows, SettingsPage, group, setter};
use crate::settings::{BADGE_GROUPS, Settings};
use crate::theme;
use crate::widgets::input::text_field;
use crate::widgets::{self, ButtonStyle, Select, Slider, button, toggle};

impl SettingsPage {
    pub(super) fn render_chat(&self, r: Rows, s: &Settings) -> Vec<AnyElement> {
        let app = self.app_state.clone();
        let mut font_options: Vec<(SharedString, SharedString)> = vec![("".into(), "Default".into())];
        font_options.extend(self.fonts.iter().map(|f| (f.clone(), f.clone())));
        vec![
            group(
                "Text",
                vec![
                    r.row(
                        "Font",
                        "Font used for chat messages",
                        Select::new(
                            "font",
                            font_options,
                            s.chat.font_family.clone(),
                            setter(&app, |s, v: SharedString| s.chat.font_family = v.to_string()),
                        )
                        .width(px(240.))
                        .preview_fonts(),
                    ),
                    r.row(
                        format!("Font size — {:.0}px", s.chat.font_size),
                        "",
                        Slider::new("font-size", s.chat.font_size, 10.0, 24.0, setter(&app, |s, v: f32| s.chat.font_size = v))
                            .step(1.0)
                            .width(px(240.)),
                    ),
                    r.row(
                        format!("Emote size — {:.0}%", s.chat.emote_scale * 100.0),
                        "Relative to their normal 28px height",
                        Slider::new("emote-scale", s.chat.emote_scale, 0.5, 3.0, setter(&app, |s, v: f32| s.chat.emote_scale = v))
                            .step(0.05)
                            .width(px(240.)),
                    ),
                ],
            ),
            group(
                "Messages",
                vec![
                    r.row("Show timestamps", "", toggle("ts", s.chat.show_timestamps, setter(&app, |s, v: bool| s.chat.show_timestamps = v))),
                    r.row("24-hour timestamps", "", toggle("ts24", s.chat.timestamp_24h, setter(&app, |s, v: bool| s.chat.timestamp_24h = v))),
                    r.row(
                        "Alternate row background",
                        "",
                        toggle("alt", s.chat.alternate_background, setter(&app, |s, v: bool| s.chat.alternate_background = v)),
                    ),
                    r.row(
                        "Highlight mentions",
                        "Messages mentioning you are highlighted",
                        toggle("mentions", s.chat.highlight_mentions, setter(&app, |s, v: bool| s.chat.highlight_mentions = v)),
                    ),
                    r.row(
                        "Show deleted messages",
                        "Otherwise replaced with <message deleted>",
                        toggle("deleted", s.chat.show_deleted_messages, setter(&app, |s, v: bool| s.chat.show_deleted_messages = v)),
                    ),
                ],
            ),
            group(
                "Loading and tabs",
                vec![
                    r.row(
                        "Load recent messages",
                        "Fetch chat history when joining (recent-messages.robotty.de)",
                        toggle("recent", s.chat.load_recent_messages, setter(&app, |s, v: bool| s.chat.load_recent_messages = v)),
                    ),
                    r.row(
                        format!("Message limit — {}", s.chat.max_messages),
                        "Older messages are removed while you are scrolled to the bottom",
                        Slider::new(
                            "limit",
                            s.chat.max_messages as f32,
                            100.0,
                            5000.0,
                            setter(&app, |s, v: f32| s.chat.max_messages = v as usize),
                        )
                        .step(100.0)
                        .width(px(240.)),
                    ),
                    r.row(
                        "Chat follows the stream tab",
                        "Switching stream tabs above the player switches the pinned chat tab to that stream",
                        toggle("follow-tab", s.chat.follow_watch_tab, setter(&app, |s, v: bool| s.chat.follow_watch_tab = v)),
                    ),
                    r.row(
                        "Chat follows the stream you listen to",
                        "Side by side: the pinned chat tab switches to the stream you click (the one with the sound)",
                        toggle("follow-focus", s.chat.follow_focused_stream, setter(&app, |s, v: bool| s.chat.follow_focused_stream = v)),
                    ),
                    r.row(
                        "Combine side-by-side chats",
                        "Side by side: the pinned chat tab shows every stream's chat in one, each line marked with its channel (also the chat button under the video)",
                        toggle(
                            "combine-multi",
                            s.chat.combine_multistream_chat,
                            setter(&app, |s, v: bool| s.chat.combine_multistream_chat = v),
                        ),
                    ),
                    r.row(
                        "Reuse open chat tabs",
                        "When you watch a channel that already has its own tab, the pinned tab shows that chat instead of loading it again",
                        toggle("reuse-chats", s.chat.reuse_open_chats, setter(&app, |s, v: bool| s.chat.reuse_open_chats = v)),
                    ),
                ],
            ),
        ]
    }

    pub(super) fn render_emotes(&self, r: Rows, s: &Settings) -> Vec<AnyElement> {
        let app = self.app_state.clone();
        vec![
            group(
                "Providers",
                vec![
                    r.row("7TV emotes", "", toggle("7tv", s.chat.seventv_emotes, setter(&app, |s, v: bool| s.chat.seventv_emotes = v))),
                    r.row(
                        "Show unlisted 7TV emotes",
                        "7TV emotes that aren't approved for public listing (hidden by default)",
                        toggle("unlisted-7tv", s.chat.show_unlisted_7tv, setter(&app, |s, v: bool| s.chat.show_unlisted_7tv = v)),
                    ),
                    r.row("BetterTTV emotes", "", toggle("bttv", s.chat.bttv_emotes, setter(&app, |s, v: bool| s.chat.bttv_emotes = v))),
                    r.row("FrankerFaceZ emotes", "", toggle("ffz", s.chat.ffz_emotes, setter(&app, |s, v: bool| s.chat.ffz_emotes = v))),
                    r.row(
                        "Animate emotes",
                        "Show GIF/WebP animations (turn off to save CPU)",
                        toggle("anim", s.chat.animated_emotes, setter(&app, |s, v: bool| s.chat.animated_emotes = v)),
                    ),
                ],
            ),
            group(
                "Suggestions while typing",
                vec![
                    r.row(
                        "Emote suggestions",
                        "Shows matching emotes above the message box (Tab to complete, ↑/↓ to choose)",
                        toggle("autocomplete", s.chat.autocomplete, setter(&app, |s, v: bool| s.chat.autocomplete = v)),
                    ),
                    r.row(
                        "Favorite emotes first",
                        "Emotes you favorited in the emote picker (right-click an emote) come first",
                        toggle(
                            "fav-first",
                            s.chat.autocomplete_favorites_first,
                            setter(&app, |s, v: bool| s.chat.autocomplete_favorites_first = v),
                        ),
                    ),
                    r.row(
                        format!("Suggest after — {} characters", s.chat.autocomplete_min_chars),
                        "",
                        Slider::new(
                            "ac-min",
                            s.chat.autocomplete_min_chars as f32,
                            1.0,
                            5.0,
                            setter(&app, |s, v: f32| s.chat.autocomplete_min_chars = v as usize),
                        )
                        .step(1.0)
                        .width(px(240.)),
                    ),
                ],
            ),
        ]
    }

    pub(super) fn render_badges(&self, r: Rows, s: &Settings) -> Vec<AnyElement> {
        let app = self.app_state.clone();
        let hidden = s.chat.hidden_badges.clone();
        let on_all = s.chat.show_badges;
        let kinds = BADGE_GROUPS
            .iter()
            .map(|g| {
                let on = !hidden.contains(g.key);
                let key = g.key.to_string();
                let app = app.clone();
                let row = r.row(
                    g.label,
                    g.description,
                    toggle(SharedString::from(format!("badge-{}", g.key)), on, move |v, _, cx| {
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
                    }),
                );
                div().when(!on_all, |d| d.opacity(0.5)).child(row).into_any_element()
            })
            .collect();
        vec![
            group(
                "All badges",
                vec![r.row(
                    "Show badges",
                    "Master switch for every badge below",
                    toggle("badges", on_all, setter(&app, |s, v: bool| s.chat.show_badges = v)),
                )],
            ),
            group("Kinds", kinds),
        ]
    }

    pub(super) fn render_filters(&self, r: Rows, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let app = self.app_state.clone();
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
                .border(theme::border_px())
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
            .child(text_field(&self.phrase_input, window, cx).w(px(220.)).h(px(theme::spacing::CONTROL_H)).px_2())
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
            group(
                "Chat sounds",
                vec![
                    r.row(
                        "Mention sound",
                        "When someone mentions your name",
                        Select::new(
                            "mention-sound",
                            sound_opts.clone(),
                            crate::sound::resolve(&s.chat.mention_sound),
                            setter(&app, |s, v: SharedString| {
                                crate::sound::play(&v);
                                s.chat.mention_sound = v.to_string()
                            }),
                        )
                        .width(px(200.)),
                    ),
                    r.row(
                        "First-time chatter alerts",
                        "In channels you moderate: highlight someone's first message and play a sound",
                        toggle("first-alert", s.chat.first_chatter_alert, setter(&app, |s, v: bool| s.chat.first_chatter_alert = v)),
                    ),
                    r.row(
                        "First-time chatter sound",
                        "",
                        Select::new(
                            "first-sound",
                            sound_opts,
                            crate::sound::resolve(&s.chat.first_chatter_sound),
                            setter(&app, |s, v: SharedString| {
                                crate::sound::play(&v);
                                s.chat.first_chatter_sound = v.to_string()
                            }),
                        )
                        .width(px(200.)),
                    ),
                ],
            ),
        ]
    }
}
