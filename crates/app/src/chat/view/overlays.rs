use std::rc::Rc;

use gpui::{
    AnyElement, AppContext, AsyncApp, Context, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div,
    prelude::*, px,
};
use twitch::emotes::Provider;

use super::messages::{emote_url, render_fragments};
use super::{ChatView, ChatViewEvent, UserCard};
use crate::chat::line_element::HoverKind;
use crate::chat::message::ChatLine;
use crate::emote_store::EmoteStore;
use crate::runtime;
use crate::theme;
use crate::userdata::UserTag;
use crate::widgets::input::{InputEvent, TextInput};
use crate::widgets::{self, icon, icon_button};

impl ChatView {
    pub(super) fn open_user_card(
        &mut self,
        user_id: String,
        login: String,
        display_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let note_text = self
            .app_state
            .read(cx)
            .marks
            .get(&user_id, &login)
            .map(|m| m.note.clone())
            .unwrap_or_default();
        let note = cx.new(|cx| {
            let mut i = TextInput::new("Add a private note…", cx);
            i.set_text(note_text, cx);
            i
        });
        let (uid, lg, dn) = (user_id.clone(), login.clone(), display_name.clone());
        let sub = cx.subscribe_in(&note, window, move |this: &mut ChatView, note, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Changed | InputEvent::Submit) {
                let text = note.read(cx).text().to_string();
                let (uid, lg, dn) = (uid.clone(), lg.clone(), dn.clone());
                this.app_state.update(cx, |s, cx| s.update_mark(&uid, &lg, &dn, cx, |m| m.note = text));
            }
        });
        self.user_card = Some(UserCard {
            user_id: user_id.clone(),
            login: login.clone(),
            display_name,
            note,
            info: None,
            _sub: sub,
        });
        cx.notify();

        let helix = self.app_state.read(cx).helix.clone();
        if let Some(helix) = helix {
            cx.spawn(async move |this: WeakEntity<ChatView>, cx: &mut AsyncApp| {
                let info = runtime::spawn(async move {
                    if user_id.is_empty() {
                        helix.user_by_login(&login).await.ok().flatten()
                    } else {
                        helix.users_by_id(&[user_id]).await.ok().and_then(|mut v| v.pop())
                    }
                })
                .await;
                this.update(cx, |this, cx| {
                    if let Some(card) = this.user_card.as_mut() {
                        card.info = info;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    pub(super) fn render_user_card(&self, card: &UserCard, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let state = self.app_state.read(cx);
        let mark = state.marks.get(&card.user_id, &card.login).cloned().unwrap_or_default();
        let avatar = card.info.as_ref().map(|u| u.profile_image_url.clone()).unwrap_or_default();
        let created = card
            .info
            .as_ref()
            .map(|u| format!("Account created {}", widgets::relative_time(&u.created_at)))
            .unwrap_or_default();
        let recent: Vec<Rc<ChatLine>> = self
            .lines
            .iter()
            .rev()
            .filter(|l| {
                !l.system && (l.msg.user_id == card.user_id && !card.user_id.is_empty() || l.msg.login.eq_ignore_ascii_case(&card.login))
            })
            .take(15)
            .cloned()
            .collect();
        let settings = state.settings.chat.clone();
        let tag_buttons = UserTag::ALL.iter().map(|tag| {
            let active = mark.tag == Some(*tag);
            let (uid, login, dn) = (card.user_id.clone(), card.login.clone(), card.display_name.clone());
            let tag = *tag;
            let app_state = self.app_state.clone();
            div()
                .id(SharedString::from(format!("tag-{}", tag.label())))
                .px_2()
                .py_1()
                .rounded(theme::radius_sm())
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .border(theme::border_px())
                .border_color(theme::tag_color(tag))
                .text_color(if active { theme::on_tag() } else { theme::tag_color(tag) })
                .when(active, |d| d.bg(theme::tag_color(tag)))
                .child(tag.label())
                .on_click(move |_, _, cx| {
                    app_state.update(cx, |s, cx| {
                        s.update_mark(&uid, &login, &dn, cx, |m| m.tag = if active { None } else { Some(tag) })
                    });
                })
        });
        let login_for_profile = card.login.clone();
        let mention = card.display_name.clone();
        div()
            .id("user-card")
            .occlude()
            .absolute()
            .top_2()
            .left_2()
            .right_2()
            .max_h(gpui::relative(0.92))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(theme::radius_md())
            .bg(theme::surface_2())
            .border(theme::border_px())
            .border_color(theme::border())
            .shadow(theme::popover_shadow())
            .text_size(px(13.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(widgets::avatar(avatar, px(44.)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(widgets::fit_name("card-name", card.display_name.clone()).font_weight(FontWeight::BOLD).text_color(theme::text()))
                            .child(div().text_xs().text_color(theme::text_dim()).child(created)),
                    )
                    .child(icon_button("close-card", "x", cx.listener(|this, _, _, cx| {
                        this.user_card = None;
                        cx.notify();
                    }))),
            )
            .child(div().flex().gap_1p5().children(tag_buttons))
            .child(crate::widgets::input::text_field(&card.note, window, cx))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(widgets::button("card-profile", "Profile", widgets::ButtonStyle::Secondary, cx.listener(move |this, _, _, cx| {
                        this.user_card = None;
                        cx.emit(ChatViewEvent::OpenProfile(login_for_profile.clone()));
                    })))
                    .child(widgets::button("card-mention", "Mention", widgets::ButtonStyle::Secondary, cx.listener(move |this, _, window, cx| {
                        this.user_card = None;
                        this.insert_text(&format!("@{mention}"), window, cx);
                    }))),
            )
            .child(widgets::section_title("Recent messages"))
            .child(
                div()
                    .id("card-recent")
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .flex_col()
                    .gap_1()
                    .overflow_y_scroll()
                    .children(recent.into_iter().rev().enumerate().map(|(i, l)| {
                        div()
                            .id(("recent", i))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x(px(3.))
                            .text_color(theme::text())
                            .child(div().text_color(theme::text_dim()).text_xs().child(l.time.clone()))
                            .children(render_fragments(&l, 10_000 + i * 100, &settings, cx))
                    })),
            )
            .into_any_element()
    }

    pub(super) fn render_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (ix, pos) = self.menu?;
        let line = self.lines.get(ix)?.clone();

        let msg = &line.msg;
        let can_reply = self.replay.is_none() && !msg.id.is_empty() && self.app_state.read(cx).my_login().is_some();
        let saved = self.app_state.read(cx).is_snippet(&msg.id);
        let mut items: Vec<(&'static str, String, Rc<dyn Fn(&mut ChatView, &mut Window, &mut Context<ChatView>)>)> = Vec::new();
        if let Some(text) = self.line_shared.selected_text(&self.lines) {
            items.push((
                "note",
                "Copy selected text".into(),
                Rc::new(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()))),
            ));
        }
        if can_reply {
            let l = line.clone();
            items.push(("message", "Reply".into(), Rc::new(move |this, window, cx| this.start_reply(&l, window, cx))));
        }
        if let Some(t) = msg.thread_id.clone() {
            items.push((
                "users",
                "View thread".into(),
                Rc::new(move |this, _, cx| {
                    this.thread = Some(t.clone());
                    cx.notify();
                }),
            ));
        }
        let text = msg.text.clone();
        items.push((
            "note",
            "Copy message".into(),
            Rc::new(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()))),
        ));
        let with_user = format!("{}: {}", msg.display_name, msg.text);
        items.push((
            "user",
            "Copy with username".into(),
            Rc::new(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(with_user.clone()))),
        ));
        if !msg.id.is_empty() {
            let b = crate::userdata::Snippet {
                id: msg.id.clone(),
                channel: if msg.channel.is_empty() { self.channel.clone() } else { msg.channel.clone() },
                login: msg.login.clone(),
                display_name: msg.display_name.clone(),
                color: msg.color.clone(),
                text: msg.text.clone(),
                sent_at_ms: msg.timestamp_ms,
                saved_at: chrono::Utc::now().timestamp(),
            };
            items.push((
                "star",
                if saved { "Remove snippet" } else { "Save as snippet" }.into(),
                Rc::new(move |this, _, cx| {
                    let b = b.clone();
                    this.app_state.update(cx, |s, cx| s.toggle_snippet(b, cx));
                }),
            ));
        }
        let _ = window;
        Some(
            widgets::Popover::new(
                "chat-menu",
                div()
                    .flex()
                    .flex_col()
                    .py_1()
                    .children(items.into_iter().enumerate().map(|(i, (icon_name, label, action))| {
                        widgets::menu_item(
                            ("chat-menu-item", i),
                            icon_name,
                            label,
                            cx.listener(move |this, _, window, cx| {
                                this.menu = None;
                                action(this, window, cx);
                                cx.notify();
                            }),
                        )
                    })),
            )
            .position(pos)
            .priority(theme::z::MENU)
            .width(px(200.))
            .no_padding()
            .on_dismiss(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .into_any_element(),
        )
    }

    pub(super) fn render_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let root = self.thread.clone()?;
        let ixs: Vec<usize> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l.msg.id == root || l.msg.thread_id.as_deref() == Some(root.as_str()))
            .map(|(i, _)| i)
            .collect();
        let quoted = self
            .lines
            .iter()
            .find(|l| l.msg.thread_id.as_deref() == Some(root.as_str()))
            .and_then(|l| l.msg.reply_to.clone())
            .filter(|_| !self.lines.iter().any(|l| l.msg.id == root));
        let root_line = self.lines.iter().find(|l| l.msg.id == root).cloned();
        let can_reply = self.replay.is_none() && self.app_state.read(cx).my_login().is_some();
        let rows: Vec<AnyElement> = ixs.iter().map(|&ix| self.render_line(ix, window, cx)).collect();
        let count = rows.len();
        Some(
            div()
                .id("chat-thread")
                .absolute()
                .top(px(theme::spacing::CHAT_HEADER_H))
                .left_0()
                .right_0()
                .max_h(gpui::relative(0.55))
                .flex()
                .flex_col()
                .bg(theme::surface_2())
                .border_b(theme::border_px())
                .border_color(theme::border())
                .occlude()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(px(32.))
                        .px_3()
                        .flex_none()
                        .border_b(theme::border_px())
                        .border_color(theme::border())
                        .child(icon("users").size_3p5().text_color(theme::accent_ink()))
                        .child(
                            widgets::label_text(format!("Thread // {count} message{}", if count == 1 { "" } else { "s" }), 10.)
                                .text_color(theme::text_muted()),
                        )
                        .child(div().flex_1())
                        .when_some(root_line.filter(|_| can_reply), |d, l| {
                            d.child(
                                widgets::button("thread-reply", "Reply", widgets::ButtonStyle::Secondary, cx.listener(move |this, _, window, cx| {
                                    this.start_reply(&l, window, cx);
                                }))
                                .py_0p5(),
                            )
                        })
                        .child(icon_button("close-thread", "x", cx.listener(|this, _, _, cx| {
                            this.thread = None;
                            cx.notify();
                        }))),
                )
                .child(
                    div()
                        .id("chat-thread-lines")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .py_1()
                        .when_some(quoted, |d, (name, body)| {
                            d.child(div().px_3().py_1().text_xs().text_color(theme::text_dim()).child(format!("@{name}: {body}")))
                        })
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_hover(&self, window: &Window) -> Option<AnyElement> {
        let hover = self.line_shared.hover.borrow().clone().or_else(|| self.pin_shared.hover.borrow().clone())?;
        let content: AnyElement = match hover.kind {
            HoverKind::Emote(e) => {
                let mut subtitle = EmoteStore::provider_label(e.provider, e.scope);
                if let Some(o) = e.owner.as_ref().filter(|_| e.provider != Provider::Twitch) {
                    subtitle = format!("{subtitle} · by {o}");
                }
                let url = emote_url(&e, 96. * window.scale_factor());
                tooltip_card(Some(url), e.name.clone(), subtitle)
            }
            HoverKind::Badge(b) => tooltip_card(Some(b.url.clone()), b.title.clone(), b.provider.label().to_string()),
            HoverKind::Note(tag, note) => tooltip_card(None, tag.map(|t| t.label()).unwrap_or("Note").to_string(), note),
        };
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(hover.position)
                    .anchor(gpui::Anchor::BottomLeft)
                    .snap_to_window_with_margin(px(theme::spacing::POPOVER_MARGIN))
                    .child(div().mb_1().child(content)),
            )
            .with_priority(theme::z::TOOLTIP)
            .into_any_element(),
        )
    }
}

fn tooltip_card(image: Option<String>, title: String, subtitle: String) -> AnyElement {
    widgets::tooltip_card(image, title, subtitle, px(96.))
}
