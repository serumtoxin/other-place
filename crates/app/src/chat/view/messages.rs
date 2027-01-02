use std::rc::Rc;

use gpui::{
    AnyElement, App, AsyncApp, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, WeakEntity, Window, div, list, prelude::*, px,
};
use twitch::emotes::Provider;

use super::ChatView;
use crate::chat::line_element::{Hit, MessageElement};
use crate::chat::message::{ChatLine, Fragment};
use crate::emote_store::{EmoteRef, EmoteStore};
use crate::settings::ChatSettings;
use crate::theme;
use crate::widgets::{self, ImageTooltip};

impl ChatView {
    pub(super) fn at_bottom(&self) -> bool {
        self.list.logical_scroll_top().item_ix >= self.list.item_count()
    }

    pub(super) fn render_line(&mut self, ix: usize, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(line) = self.lines.get(ix).cloned() else { return div().into_any_element() };
        let Some(style) = self.line_style.clone() else { return div().into_any_element() };
        let mark = if line.system {
            None
        } else {
            self.app_state.read(cx).marks.get(&line.msg.user_id, &line.msg.login).cloned()
        };
        let tag = mark.as_ref().and_then(|m| m.tag);
        let note = mark.map(|m| m.note).filter(|n| !n.trim().is_empty());
        let weak = cx.entity().downgrade();
        let on_hit: Rc<dyn Fn(Hit, &mut Window, &mut App)> = Rc::new(move |hit, window, cx| {
            weak.update(cx, |this, cx| match hit {
                Hit::Name { user_id, login, display_name, channel } => this.open_user_card(user_id, login, display_name, channel, window, cx),
                Hit::Mention { login, channel } => this.open_user_card(String::new(), login.clone(), login, channel, window, cx),
                Hit::Link(url) => cx.open_url(&url),
                Hit::Thread(ix) => {
                    this.thread = this.lines.get(ix).and_then(|l| l.msg.thread_id.clone());
                    this.menu = None;
                    cx.notify();
                }
                Hit::Menu(ix, pos) => {
                    this.menu = Some((ix, pos));
                    cx.notify();
                }
                Hit::ToggleGift(group) => {
                    let line = this.lines.iter().rev().find(|l| l.msg.gift_group.as_deref() == Some(group.as_str()) && l.gift.borrow().is_some());
                    if let Some(line) = line {
                        if let Some(g) = line.gift.borrow_mut().as_mut() {
                            g.expanded = !g.expanded;
                        }
                        *line.layout.borrow_mut() = None;
                    }
                    cx.notify();
                }
            })
            .ok();
        });
        MessageElement::new(line, ix, style, tag, note, self.line_shared.clone(), on_hit).into_any_element()
    }

    pub(super) fn on_scrolled(&mut self, cx: &mut Context<Self>) {
        self.scroll_seen = Some(std::time::Instant::now());
        self.bar_hide = Some(cx.spawn(async move |this: WeakEntity<ChatView>, cx: &mut AsyncApp| {
            cx.background_executor().timer(std::time::Duration::from_millis(1300)).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        }));
        cx.notify();
    }

    pub(super) fn render_scrollbar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.search.is_some() {
            return None;
        }
        let vh = self.list.viewport_bounds().size.height;
        let max = self.list.max_offset_for_scrollbar().y;
        if max <= px(1.) || vh <= px(1.) {
            return None;
        }
        let top = -self.list.scroll_px_offset_for_scrollbar().y;
        let recent = self.scroll_seen.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(1200));
        let shown = recent || self.bar_hover || self.bar_drag.is_some();
        let thumb_h = (vh * (vh / (vh + max))).max(px(28.));
        let y = (vh - thumb_h) * (top / max).clamp(0., 1.);
        Some(
            div()
                .id("chat-scrollbar")
                .absolute()
                .top_0()
                .right_0()
                .w(px(12.))
                .h_full()
                .on_hover(cx.listener(|this, h: &bool, _, cx| {
                    this.bar_hover = *h;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("chat-scroll-thumb")
                        .absolute()
                        .top(y)
                        .right(px(2.))
                        .w(px(if self.bar_hover || self.bar_drag.is_some() { 8. } else { 5. }))
                        .h(thumb_h)
                        .rounded_full()
                        .bg(theme::text_muted())
                        .opacity(if shown { 0.55 } else { 0. })
                        .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.list.scrollbar_drag_started();
                            this.bar_drag = Some((e.position.y, top));
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    pub(super) fn drag_scrollbar(&mut self, mouse_y: gpui::Pixels, cx: &mut Context<Self>) {
        let Some((start_y, start_top)) = self.bar_drag else { return };
        let vh = self.list.viewport_bounds().size.height;
        let max = self.list.max_offset_for_scrollbar().y;
        let thumb_h = (vh * (vh / (vh + max))).max(px(28.));
        let track = (vh - thumb_h).max(px(1.));
        let new_top = (start_top + (mouse_y - start_y) * (max / track)).max(px(0.)).min(max);
        self.list.set_offset_from_scrollbar(gpui::point(px(0.), new_top));
        self.scroll_seen = Some(std::time::Instant::now());
        cx.notify();
    }

    pub(super) fn render_message_list(&self, settings: &ChatSettings, at_bottom: bool, cx: &mut Context<Self>) -> AnyElement {
        let scrolled = self.search.is_none() && self.list.scroll_px_offset_for_scrollbar().y < px(-0.5);
        let messages = match &self.search {
            Some(s) if !s.hits.is_empty() => list(
                s.list.clone(),
                cx.processor(|this, i, window, cx| {
                    let ix = this.search.as_ref().and_then(|s| s.hits.get(i).copied()).unwrap_or(usize::MAX);
                    this.render_line(ix, window, cx)
                }),
            )
            .size_full()
            .into_any_element(),
            Some(s) if !s.input.read(cx).text().trim().is_empty() => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(theme::text::LG))
                .text_color(theme::text_dim())
                .child("No matching messages")
                .into_any_element(),
            _ => list(self.list.clone(), cx.processor(|this, ix, window, cx| this.render_line(ix, window, cx)))
                .size_full()
                .into_any_element(),
        };

        div()
            .id("chat-messages")
            .relative()
            .flex_1()
            .min_h_0()
            .text_size(px(settings.font_size))
            .line_height(px((settings.font_size * 1.45).round()))
            .when(!settings.font_family.is_empty(), |d| d.font_family(settings.font_family.clone()))
            .child(messages)
            .when(scrolled, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(18.))
                        .bg(gpui::linear_gradient(
                            180.,
                            gpui::linear_color_stop(theme::chat_surface(), 0.),
                            gpui::linear_color_stop(theme::chat_surface().opacity(0.), 1.),
                        )),
                )
            })
            .children(self.render_scrollbar(cx))
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| {
                if this.bar_drag.is_some() {
                    if e.dragging() {
                        this.drag_scrollbar(e.position.y, cx);
                    } else {
                        this.bar_drag = None;
                        this.list.scrollbar_drag_ended();
                    }
                }
            }))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.bar_drag.take().is_some() {
                    this.list.scrollbar_drag_ended();
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered && this.line_shared.hover.borrow_mut().take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.pin_shared.has_selection() {
                    this.pin_shared.clear_selection();
                    cx.notify();
                }
            }))
            .when(!at_bottom, |d| {
                d.child(
                    div()
                        .absolute()
                        .bottom_2()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            widgets::button("more-below", "More messages below", widgets::ButtonStyle::Primary, cx.listener(|this, _, _, cx| {
                                let n = this.lines.len();
                                this.list.scroll_to(gpui::ListOffset { item_ix: n, offset_in_item: px(0.) });
                                cx.notify();
                            }))
                            .shadow(theme::popover_shadow()),
                        ),
                )
            })
            .into_any_element()
    }
}

pub fn emote_element(emote: &EmoteRef, overlays: &[EmoteRef], id: usize, height: gpui::Pixels, animate: bool) -> AnyElement {
    let url = if animate || !emote.animated { emote.url.clone() } else { emote.url_static.clone() };
    let width = emote.aspect.map(|a| height * a);
    let base = crate::images::img(url.clone()).id(widgets::img_id("emote", &format!("{id}:{url}"))).h(height).flex_none();
    let base = match width {
        Some(w) => base.w(w),
        None => base,
    };
    let (large, name, subtitle) = (
        emote.clone(),
        emote.name.clone(),
        EmoteStore::provider_label(emote.provider, emote.scope),
    );
    let subtitle = match &emote.owner {
        Some(o) if emote.provider != Provider::Twitch => format!("{subtitle} · by {o}"),
        _ => subtitle,
    };
    if overlays.is_empty() {
        return base
            .tooltip(move |window, cx| ImageTooltip::view(emote_url(&large, 112. * window.scale_factor()), name.clone(), subtitle.clone(), px(112.), cx))
            .into_any_element();
    }
    div()
        .id(("emote-stack", id))
        .relative()
        .flex_none()
        .child(base)
        .children(overlays.iter().enumerate().map(|(i, o)| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child({
                    let u = if animate { o.url.clone() } else { o.url_static.clone() };
                    crate::images::img(u.clone()).id(widgets::img_id("overlay", &format!("{}:{u}", id * 16 + i))).h(height)
                })
        }))
        .tooltip(move |window, cx| ImageTooltip::view(emote_url(&large, 112. * window.scale_factor()), name.clone(), subtitle.clone(), px(112.), cx))
        .into_any_element()
}

pub fn emote_url(emote: &EmoteRef, height: f32) -> String {
    let sizes: &[(f32, &str)] = match emote.provider {
        Provider::Twitch => &[(28., "/1.0"), (56., "/2.0"), (112., "/3.0")],
        Provider::SevenTv => &[(32., "/1x."), (64., "/2x."), (96., "/3x."), (128., "/4x.")],
        Provider::Bttv => &[(28., "/1x."), (56., "/2x."), (112., "/3x.")],
        Provider::Ffz => return emote.url_large.clone(),
    };
    let large = sizes[sizes.len() - 1].1;
    let pick = sizes.iter().find(|(h, _)| *h >= height).map_or(large, |s| s.1);
    match emote.url_large.rfind(large) {
        Some(i) if pick != large => format!("{}{pick}{}", &emote.url_large[..i], &emote.url_large[i + large.len()..]),
        _ => emote.url_large.clone(),
    }
}

pub(super) fn render_fragments(line: &ChatLine, id_base: usize, settings: &ChatSettings, cx: &mut Context<ChatView>) -> Vec<AnyElement> {
    let emote_h = px((28.0 * settings.emote_scale).round());
    line.fragments
        .iter()
        .enumerate()
        .map(|(i, f)| match f {
            Fragment::Word(w) => div().child(w.clone()).into_any_element(),
            Fragment::Emote { emote, overlays } => emote_element(emote, overlays, id_base + i, emote_h, settings.animated_emotes),
            Fragment::Mention(m) => {
                let login = m.trim_start_matches('@').trim_end_matches([',', '.', ':', '!', '?']).to_string();
                let channel = line.msg.channel.clone();
                div()
                    .id(("mention", id_base + i))
                    .font_weight(FontWeight::BOLD)
                    .cursor_pointer()
                    .child(m.clone())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_user_card(String::new(), login.to_lowercase(), login.clone(), channel.clone(), window, cx);
                    }))
                    .into_any_element()
            }
            Fragment::Link(url) => {
                let target = if url.starts_with("http") { url.to_string() } else { format!("https://{url}") };
                div()
                    .id(("link", id_base + i))
                    .text_color(theme::link())
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child(url.clone())
                    .on_click(move |_, _, cx| cx.open_url(&target))
                    .into_any_element()
            }
        })
        .collect()
}
