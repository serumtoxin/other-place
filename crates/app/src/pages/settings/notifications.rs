use gpui::{
    AnyElement, Context, FontWeight, ParentElement, SharedString, Styled, div, prelude::*, px,
};

use super::{Rows, SettingsPage, group, note, setter};
use crate::settings::Settings;
use crate::theme;
use crate::widgets::{self, Select, toggle};

impl SettingsPage {
    pub(super) fn render_notifications(&self, r: Rows, s: &Settings) -> Vec<AnyElement> {
        let app = self.app_state.clone();
        let channels: Vec<(String, crate::settings::ChannelNotify)> =
            s.notifications.channels.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let channel_rows: Vec<AnyElement> = if channels.is_empty() {
            vec![r.block(note(
                "No channels yet. Use the bell on a channel (watch page, profile or Following) to turn notifications on.",
            ))]
        } else {
            channels
                .into_iter()
                .enumerate()
                .map(|(i, (login, c))| {
                    let (l1, l2, l3) = (login.clone(), login.clone(), login.clone());
                    let switch = |label: &'static str, t: gpui::Stateful<gpui::Div>| {
                        div().flex().items_center().gap_2().child(div().text_size(px(theme::text::MD)).text_color(theme::text_muted()).child(label)).child(t)
                    };
                    let name = widgets::fit_name("notify-name", if c.name.is_empty() { login.clone() } else { c.name.clone() })
                        .flex_1()
                        .min_w_0()
                        .text_size(px(theme::text::LG))
                        .text_color(theme::text());
                    let controls = div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_4()
                        .child(switch(
                            "Live",
                            toggle(
                                SharedString::from(format!("nl-{i}")),
                                c.live,
                                setter(&app, move |s, v: bool| {
                                    if let Some(c) = s.notifications.channels.get_mut(&l1) {
                                        c.live = v;
                                    }
                                }),
                            ),
                        ))
                        .child(switch(
                            "Game changes",
                            toggle(
                                SharedString::from(format!("ng-{i}")),
                                c.game_changes,
                                setter(&app, move |s, v: bool| {
                                    if let Some(c) = s.notifications.channels.get_mut(&l2) {
                                        c.game_changes = v;
                                    }
                                }),
                            ),
                        ))
                        .child(widgets::icon_button(SharedString::from(format!("nx-{i}")), "x", {
                            let app = app.clone();
                            move |_, _, cx| {
                                let l = l3.clone();
                                app.update(cx, |st, cx| {
                                    st.update_settings(cx, |s| {
                                        s.notifications.channels.remove(&l);
                                    })
                                })
                            }
                        }));
                    let line = div().flex().gap_4();
                    r.block(if r.stacked { line.flex_col().gap_2() } else { line.items_center() }.child(name).child(controls))
                })
                .collect()
        };
        let mut groups = vec![
            group(
                "Delivery",
                vec![
                    r.row(
                        crate::notify::system_label(),
                        crate::notify::system_note(),
                        toggle("notify-system", s.notifications.system, setter(&app, |s, v: bool| s.notifications.system = v)),
                    ),
                    r.row(
                        "Sound",
                        crate::sound::source_note(),
                        Select::new(
                            "notify-sound",
                            crate::sound::choices(),
                            crate::sound::resolve(&s.notifications.sound),
                            setter(&app, |s, v: SharedString| {
                                crate::sound::play(&v);
                                s.notifications.sound = v.to_string()
                            }),
                        )
                        .width(px(200.)),
                    ),
                ],
            ),
            group("Channels", channel_rows),
        ];
        if cfg!(target_os = "macos") {
            groups.push(group(
                "When the window is closed",
                vec![r.row(
                    "Keep running in the menu bar",
                    "Closing the window leaves Other Place in the menu bar, checking for alerts and nothing else: no video, chat or pictures. Open it again or quit from there",
                    toggle("menu-bar", s.notifications.menu_bar, setter(&app, |s, v: bool| s.notifications.menu_bar = v)),
                )],
            ));
        }
        let update_note = if crate::updates::installs() {
            "Checks GitHub for newer versions and prompts you to update and restart in-app. Nothing about you is sent"
        } else {
            "Checks GitHub for newer versions and notifies you when one is out. Nothing about you is sent"
        };
        groups.push(group(
            "Updates",
            vec![r.row(
                "Check for updates",
                update_note,
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(widgets::button("check-updates-now", "Check now", widgets::ButtonStyle::Secondary, |_, _, cx| {
                        crate::updates::check_now(cx);
                    }))
                    .child(toggle(
                        "check-updates",
                        s.notifications.check_updates,
                        setter(&app, |s, v: bool| s.notifications.check_updates = v),
                    )),
            )],
        ));
        groups
    }

    pub(super) fn render_users(&self, r: Rows, s: &Settings, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let state = self.app_state.read(cx);
        let app = self.app_state.clone();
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
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .h(px(theme::spacing::CONTROL_SM_H))
                                    .px_2()
                                    .rounded_full()
                                    .bg(theme::hover())
                                    .font_family(theme::mono_font())
                                    .text_size(px(theme::text::SM))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .when_some(m.tag, |d, t| {
                                        d.child(div().size(px(6.)).rounded_full().bg(theme::tag_color(t)))
                                    })
                                    .child(m.display_name.clone()),
                            )
                            .when_some(m.tag, |d, t| {
                                d.child(div().flex_none().text_size(px(theme::text::MD)).text_color(theme::ink(theme::tag_color(t))).child(t.label()))
                            })
                            .child(widgets::fit_text("note", m.note.clone(), 1).flex_1().min_w_0().text_size(px(theme::text::MD)).text_color(theme::text_muted()))
                            .child(widgets::icon_button(("remove-mark", i), "trash", move |_, _, cx| {
                                let key = key.clone();
                                app.update(cx, |s, cx| s.remove_mark(&key, cx))
                            })),
                    )
                })
                .collect()
        };
        vec![
            group(
                "How their messages stand out (combine any)",
                vec![
                    r.row(
                        "Tint the message",
                        "Background in the mark's color",
                        toggle("mark-tint", s.chat.mark_style.tint, setter(&app, |s, v: bool| s.chat.mark_style.tint = v)),
                    ),
                    r.row(
                        "Stripe on the left",
                        "",
                        toggle("mark-stripe", s.chat.mark_style.stripe, setter(&app, |s, v: bool| s.chat.mark_style.stripe = v)),
                    ),
                    r.row(
                        "Label before the name",
                        "FRIEND / KNOWN / WATCH",
                        toggle("mark-label", s.chat.mark_style.label, setter(&app, |s, v: bool| s.chat.mark_style.label = v)),
                    ),
                    r.row(
                        "Name in the mark's color",
                        "",
                        toggle("mark-name-color", s.chat.mark_style.name_color, setter(&app, |s, v: bool| s.chat.mark_style.name_color = v)),
                    ),
                    r.row(
                        "Outline around the name",
                        "",
                        toggle("mark-border", s.chat.mark_style.name_border, setter(&app, |s, v: bool| s.chat.mark_style.name_border = v)),
                    ),
                ],
            ),
            group("Marked users", mark_rows),
        ]
    }
}
