use gpui::{
    AnyElement, AppContext, AsyncApp, Context, Entity, Focusable, IntoElement, ParentElement,
    SharedString, Styled, WeakEntity, Window, div, prelude::*, px,
};

use super::{ChatView, Completion, CompletionItem};
use crate::chat::hub::ChatHub;
use crate::chat::message::{self, ChatLine};
use crate::chat::picker::{EmotePicker, PickerEvent};
use crate::emote_store::EmoteRef;
use crate::runtime;
use crate::settings::ChatSettings;
use crate::theme;
use crate::widgets::input::{InputEvent, TextInput};
use crate::widgets::{self, icon, icon_button};

impl ChatView {
    pub(super) fn on_input_event(
        &mut self,
        input: &Entity<TextInput>,
        ev: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            InputEvent::Changed => {
                self.sent_index = None;
                self.update_completion(cx);
            }
            InputEvent::Submit => self.submit(window, cx),
            InputEvent::Tab => {
                if self.completion.is_some() {
                    self.accept_completion(cx);
                } else {
                    self.update_completion_forced(cx, true);
                    if self.completion.as_ref().is_some_and(|c| c.items.len() == 1) {
                        self.accept_completion(cx);
                    }
                }
            }
            InputEvent::Up | InputEvent::Down => {
                let up = *ev == InputEvent::Up;
                if let Some(c) = self.completion.as_mut() {
                    let n = c.items.len();
                    c.selected = if up { (c.selected + n - 1) % n } else { (c.selected + 1) % n };
                    cx.notify();
                } else if !self.sent.is_empty() {
                    let idx = match (self.sent_index, up) {
                        (None, true) => Some(self.sent.len() - 1),
                        (None, false) => None,
                        (Some(i), true) => Some(i.saturating_sub(1)),
                        (Some(i), false) => (i + 1 < self.sent.len()).then_some(i + 1),
                    };
                    let text = idx.map(|i| self.sent[i].clone()).unwrap_or_default();
                    input.update(cx, |i, cx| i.set_text(text, cx));
                    self.sent_index = idx;
                    self.completion = None;
                }
            }
            InputEvent::Escape => {
                if self.completion.take().is_none() {
                    self.picker = None;
                    self.reply_to = None;
                }
                cx.notify();
            }
            _ => {}
        }
    }

    fn submit(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let reply = self.reply_to.take();
        let helix = self.app_state.read(cx).helix.clone();
        let channel = self.channel.clone();
        match (helix.filter(|h| h.can_send_chat()), self.room_id.clone()) {
            (Some(helix), Some(room)) if !text.starts_with('/') => {
                let (t, r, text) = (text.clone(), reply.clone(), text.clone());
                cx.spawn(async move |this: WeakEntity<ChatView>, cx: &mut AsyncApp| {
                    let parent = r.as_ref().map(|r| r.id.clone());
                    let result = runtime::spawn(async move { helix.send_chat_message(&room, &t, parent.as_deref()).await }).await;
                    this.update(cx, |this, cx| match result {
                        Ok(id) => ChatHub::global(cx).read(cx).echo(&channel, &text, reply, id),
                        Err(e) => {
                            let line = message::system_line(&channel, &format!("Message not sent: {e}"));
                            this.push_line(line, cx);
                        }
                    })
                    .ok();
                })
                .detach();
            }
            _ => {
                if self.app_state.read(cx).helix.as_ref().is_some_and(|h| !h.can_send_chat()) && !self.warned_send_scope {
                    self.warned_send_scope = true;
                    let line = message::system_line(
                        &channel,
                        "Twitch may silently drop messages sent this way. Log out and back in (Settings → Account) to let Other Place send through Twitch's chat API.",
                    );
                    self.push_line(line, cx);
                }
                ChatHub::global(cx).read(cx).send(&channel, &text, reply);
            }
        }
        self.sent.push(text);
        if self.sent.len() > 100 {
            self.sent.remove(0);
        }
        self.sent_index = None;
        self.completion = None;
        self.input.update(cx, |i, cx| i.set_text("", cx));
        self.list.scroll_to(gpui::ListOffset { item_ix: self.lines.len(), offset_in_item: px(0.) });
        cx.notify();
    }

    fn update_completion(&mut self, cx: &mut Context<Self>) {
        self.update_completion_forced(cx, false);
    }

    fn update_completion_forced(&mut self, cx: &mut Context<Self>, forced: bool) {
        let settings = self.settings(cx).clone();
        let (text, cursor) = {
            let i = self.input.read(cx);
            (i.text().to_string(), i.cursor())
        };
        let before = &text[..cursor.min(text.len())];
        let word_start = before.rfind(char::is_whitespace).map(|i| i + 1).unwrap_or(0);
        let word = &before[word_start..];
        let range = word_start..cursor;

        let mut items: Vec<CompletionItem> = Vec::new();
        if let Some(prefix) = word.strip_prefix('@') {
            if !prefix.is_empty() || forced {
                let p = prefix.to_lowercase();
                items = self
                    .chatters
                    .iter()
                    .rev()
                    .filter(|c| c.to_lowercase().starts_with(&p))
                    .take(20)
                    .map(|c| CompletionItem::User(c.clone()))
                    .collect();
            }
        } else {
            let query = word.strip_prefix(':').unwrap_or(word);
            let min = if forced { 1 } else { settings.autocomplete_min_chars.max(1) };
            let enabled = settings.autocomplete || forced || word.starts_with(':');
            if enabled && query.chars().count() >= min {
                let q = query.to_lowercase();
                let all = self.store.read(cx).all_for_room(self.room_id.as_deref(), &settings);
                let mut prefix: Vec<EmoteRef> = Vec::new();
                let mut contains: Vec<EmoteRef> = Vec::new();
                for e in all {
                    let n = e.name.to_lowercase();
                    if n.starts_with(&q) {
                        prefix.push(e);
                    } else if n.contains(&q) {
                        contains.push(e);
                    }
                }
                let app = self.app_state.read(cx);
                let fav_first = settings.autocomplete_favorites_first;
                let not_fav = |e: &EmoteRef| !(fav_first && app.is_favorite_emote(e));
                prefix.sort_by_key(|e| (not_fav(e), e.name.len(), e.name.clone()));
                contains.sort_by_key(|e| (not_fav(e), e.name.len(), e.name.clone()));
                items = prefix
                    .into_iter()
                    .chain(contains)
                    .take(40)
                    .map(CompletionItem::Emote)
                    .collect();
                if forced {
                    items.extend(
                        self.chatters
                            .iter()
                            .rev()
                            .filter(|c| c.to_lowercase().starts_with(&q))
                            .take(5)
                            .map(|c| CompletionItem::User(c.clone())),
                    );
                }
            }
        }
        self.completion = (!items.is_empty()).then_some(Completion { range, items, selected: 0 });
        cx.notify();
    }

    pub(super) fn accept_completion(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.completion.take() else { return };
        let Some(item) = c.items.get(c.selected) else { return };
        let text = match item {
            CompletionItem::Emote(e) => format!("{} ", e.name),
            CompletionItem::User(u) => {
                let word = &self.input.read(cx).text()[c.range.clone()];
                if word.starts_with('@') { format!("@{u} ") } else { format!("{u} ") }
            }
        };
        self.input.update(cx, |i, cx| i.replace_range(c.range.clone(), &text, cx));
        self.completion = None;
        cx.notify();
    }

    pub(super) fn insert_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| {
            let cur = i.cursor();
            let needs_space = cur > 0 && !i.text()[..cur].ends_with(' ');
            let t = if needs_space { format!(" {text} ") } else { format!("{text} ") };
            i.replace_range(cur..cur, &t, cx);
        });
        self.completion = None;
        let fh = self.input.focus_handle(cx);
        window.focus(&fh, cx);
    }

    pub(super) fn toggle_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.take().is_some() {
            cx.notify();
            return;
        }
        let room = self.room_id.clone();
        let picker = cx.new(|cx| EmotePicker::new(room, window, cx));
        self._subs.push(cx.subscribe_in(&picker, window, |this: &mut ChatView, _, ev: &PickerEvent, window, cx| match ev {
            PickerEvent::Pick(name) => this.insert_text(name, window, cx),
            PickerEvent::Close => {
                this.picker = None;
                cx.notify();
            }
        }));
        let fh = picker.read(cx).focus_handle(cx);
        window.focus(&fh, cx);
        self.picker = Some(picker);
        cx.notify();
    }

    pub(super) fn start_reply(&mut self, line: &ChatLine, window: &mut Window, cx: &mut Context<Self>) {
        self.reply_to = Some(twitch::chat::ReplyTarget {
            id: line.msg.id.clone(),
            thread_id: line.msg.thread_id.clone(),
            name: line.msg.display_name.clone(),
            body: line.msg.text.clone(),
        });
        let fh = self.input.focus_handle(cx);
        window.focus(&fh, cx);
        cx.notify();
    }

    pub(super) fn render_composer(
        &self,
        settings: &ChatSettings,
        logged_in: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let completion = self.completion.as_ref().map(|c| {
            div()
                .id("completion")
                .occlude()
                .absolute()
                .bottom_full()
                .left_0()
                .right_0()
                .mb_1()
                .max_h(px(220.))
                .overflow_y_scroll()
                .p_1()
                .rounded(theme::radius_md())
                .bg(theme::surface_2())
                .border(theme::border_px())
                .border_color(theme::border())
                .shadow(theme::popover_shadow())
                .flex()
                .flex_col()
                .children(c.items.iter().enumerate().map(|(i, item)| {
                    let selected = i == c.selected;
                    let row = div()
                        .id(("completion-item", i))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded(theme::radius_sm())
                        .cursor_pointer()
                        .text_sm()
                        .when(selected, |d| d.bg(theme::accent_soft()))
                        .hover(|s| s.bg(theme::hover()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(c) = this.completion.as_mut() {
                                c.selected = i;
                            }
                            this.accept_completion(cx);
                        }));
                    match item {
                        CompletionItem::Emote(e) => row
                            .child(div().w(px(36.)).flex().justify_center().child(crate::images::img(e.url.clone()).h(px(24.))))
                            .child(div().flex_1().text_color(theme::text()).child(e.name.clone()))
                            .child(div().text_xs().text_color(theme::text_dim()).child(e.provider.label())),
                        CompletionItem::User(u) => row
                            .child(div().w(px(36.)).flex().justify_center().child(icon("user")))
                            .child(div().flex_1().text_color(theme::text()).child(u.clone())),
                    }
                }))
        });

        let picker = self.picker.clone().map(|p| {
            div()
                .absolute()
                .bottom_full()
                .right_0()
                .left_0()
                .mb_1()
                .child(p)
        });

        let reply = self.reply_to.clone().map(|r| {
            let name = r.name;
            div()
                .flex()
                .items_center()
                .justify_between()
                .px_2()
                .text_xs()
                .text_color(theme::text_muted())
                .child(format!("Replying to @{name}"))
                .child(icon_button("cancel-reply", "x", cx.listener(|this, _, _, cx| {
                    this.reply_to = None;
                    cx.notify();
                })))
        });

        let input_focused = self.input.read(cx).is_focused(window);
        div()
            .relative()
            .flex()
            .flex_col()
            .gap_1p5()
            .p_2()
            .bg(theme::chat_surface())
            .border_t(theme::border_px())
            .border_color(theme::border())
            .children(completion)
            .children(picker)
            .children(reply)
            .when(self.combined(), |d| {
                let this = cx.entity();
                let opts: Vec<(SharedString, SharedString)> =
                    self.channels.iter().map(|c| (c.clone().into(), format!("#{c}").into())).collect();
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child("Send to")
                        .child(
                            widgets::Select::new("chat-target", opts, self.channel.clone(), move |v, _, cx| {
                                this.update(cx, |c, cx| c.set_target(&v, cx))
                            })
                            .upwards()
                            .width(px(170.)),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl_3()
                    .pr_1()
                    .rounded(theme::radius_sm())
                    .bg(theme::well())
                    .border(theme::border_px())
                    .border_color(if input_focused { theme::accent() } else { theme::border() })
                    .text_size(px(settings.font_size))
                    .when(!settings.font_family.is_empty(), |d| d.font_family(settings.font_family.clone()))
                    .text_color(theme::text())
                    .child(div().flex_1().min_w_0().py_1p5().child(self.input.clone()))
                    .child(icon_button("emote-picker", "smile", cx.listener(|this, _, window, cx| this.toggle_picker(window, cx)))),
            )
            .when(!logged_in, |d| d.child(div().text_xs().text_color(theme::text_dim()).child("Read-only — sign in to chat")))
            .into_any_element()
    }

    pub(super) fn render_replay_footer(&self) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(40.))
            .px_3()
            .border_t(theme::border_px())
            .border_color(theme::border())
            .child(widgets::label_text("Chat replay", 11.).text_color(theme::text_muted()))
            .child(div().text_xs().text_color(theme::text_dim()).child("synced to the video"))
            .into_any_element()
    }
}
