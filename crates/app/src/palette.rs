use gpui::{
    AppContext, Context, Entity, EventEmitter, Focusable, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Render, Styled, Subscription, Window, div, prelude::*, px,
};

use crate::nav::{self, NavRequest};
use crate::player_view::WatchInfo;
use crate::state::AppState;
use crate::theme;
use crate::widgets::{self, input::{InputEvent, TextInput}};

pub enum PaletteEvent {
    Closed,
}

pub struct Palette {
    input: Entity<TextInput>,
    selected: usize,
    roll: usize,
    pub open: bool,
    _sub: Subscription,
}

impl EventEmitter<PaletteEvent> for Palette {}

#[derive(Clone)]
struct Entry {
    command: String,
    hint: String,
    run: NavRequest,
}

impl Palette {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("a place, or a channel…", cx));
        let sub = cx.subscribe_in(&input, window, |this: &mut Palette, input, ev: &InputEvent, _, cx| match ev {
            InputEvent::Changed => {
                this.selected = 0;
                cx.notify();
            }
            InputEvent::Down | InputEvent::Tab => {
                let n = this.entries(input.read(cx).text(), cx).len().max(1);
                this.selected = (this.selected + 1) % n;
                cx.notify();
            }
            InputEvent::Up => {
                let n = this.entries(input.read(cx).text(), cx).len().max(1);
                this.selected = (this.selected + n - 1) % n;
                cx.notify();
            }
            InputEvent::Submit => {
                let entries = this.entries(input.read(cx).text(), cx);
                if let Some(e) = entries.get(this.selected).cloned() {
                    this.run(e, cx);
                }
            }
            InputEvent::Escape => this.close(cx),
            _ => {}
        });
        Self { input, selected: 0, roll: 0, open: false, _sub: sub }
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.close(cx);
            return;
        }
        self.open = true;
        self.selected = 0;
        self.roll = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos()) as usize;
        self.input.update(cx, |i, cx| i.set_text("", cx));
        let fh = self.input.focus_handle(cx);
        window.focus(&fh, cx);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.emit(PaletteEvent::Closed);
        cx.notify();
    }

    fn run(&mut self, e: Entry, cx: &mut Context<Self>) {
        self.close(cx);
        nav::navigate(cx, e.run);
    }

    fn entries(&self, query: &str, cx: &Context<Self>) -> Vec<Entry> {
        let q = query.trim().trim_start_matches('@').to_lowercase();
        let state = AppState::global(cx).read(cx);
        let place = |name: &str, hint: &str, run| Entry { command: format!("cd {name}"), hint: hint.into(), run };
        let mut all = vec![
            place("browse", "what's on", NavRequest::Browse),
            place("following", "your channels", NavRequest::Following),
            place("tv", "lean back", NavRequest::Tv),
            place("history", "what you watched", NavRequest::History),
            place("settings", "preferences", NavRequest::Settings),
            Entry { command: "chat".into(), hint: "show / hide the chat".into(), run: NavRequest::ToggleChat },
            Entry { command: "vertical".into(), hint: "chat below / on the side".into(), run: NavRequest::ToggleVertical },
            Entry { command: "back".into(), hint: "where you were".into(), run: NavRequest::Back },
        ];
        let mut live: Vec<(String, String, u64)> = if state.is_logged_in() && !state.live.is_empty() {
            state.live.iter().map(|s| (s.user_login.clone(), s.game_name.clone(), s.viewer_count)).collect()
        } else {
            state.popular.iter().map(|s| (s.login.clone(), s.game.clone(), s.viewers)).collect()
        };
        let visits = |login: &str| state.history.entries.iter().filter(|e| e.channel_login.eq_ignore_ascii_case(login)).count();
        live.sort_by_key(|s| (std::cmp::Reverse(visits(&s.0)), std::cmp::Reverse(s.2)));
        if !live.is_empty() {
            let (login, game, _) = &live[self.roll % live.len()];
            all.insert(0, Entry {
                command: "wander".into(),
                hint: format!("drop in somewhere · {login}, {}", game.to_lowercase()),
                run: NavRequest::Watch(WatchInfo::live(login)),
            });
        }
        for (login, game, viewers) in &live {
            let n = visits(login);
            all.push(Entry {
                command: format!("watch {login}"),
                hint: if n >= 3 {
                    format!("a regular · {} · {}", game.to_lowercase(), crate::widgets::format_count(*viewers))
                } else {
                    format!("{} · {}", game.to_lowercase(), crate::widgets::format_count(*viewers))
                },
                run: NavRequest::Watch(WatchInfo::live(login)),
            });
        }
        let mut out: Vec<Entry> = if q.is_empty() {
            all.into_iter().take(9).collect()
        } else {
            all.into_iter().filter(|e| e.command.contains(&q)).take(8).collect()
        };
        if !q.is_empty() && !q.contains(' ') {
            out.push(Entry { command: format!("open @{q}"), hint: "go to channel".into(), run: NavRequest::Profile(q) });
        }
        out
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let entries = self.entries(self.input.read(cx).text(), cx);
        let selected = self.selected.min(entries.len().saturating_sub(1));
        let rows = entries.into_iter().enumerate().map(|(i, e)| {
            let on = i == selected;
            let (verb, rest) = e.command.split_once(' ').map_or((e.command.as_str(), ""), |(a, b)| (a, b));
            let (verb, rest) = (verb.to_string(), rest.to_string());
            let entry = e.clone();
            div()
                .id(("palette-row", i))
                .flex()
                .items_center()
                .gap_3()
                .h(px(30.))
                .px_4()
                .cursor_pointer()
                .when(on, |d| d.bg(theme::surface_2()))
                .hover(|s| s.bg(theme::surface_2()))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.run(entry.clone(), cx);
                }))
                .child(widgets::mono(12.).w(px(10.)).text_color(theme::accent_ink()).child(if on { "›" } else { "" }))
                .child(
                    widgets::mono(12.5)
                        .flex()
                        .gap_2()
                        .child(div().text_color(if on { theme::accent_ink() } else { theme::text_muted() }).child(verb))
                        .child(div().text_color(theme::text()).child(rest)),
                )
                .child(div().flex_1())
                .child(widgets::mono(10.5).text_color(theme::text_dim()).max_w(px(260.)).overflow_hidden().whitespace_nowrap().child(e.hint))
        });
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(120.))
            .bg(theme::scrim())
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
            .child(
                div()
                    .w(px(600.))
                    .max_w(gpui::relative(0.92))
                    .flex()
                    .flex_col()
                    .bg(theme::bg())
                    .border(theme::border_px())
                    .border_color(theme::border())
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .h(px(28.))
                            .px_4()
                            .border_b(theme::border_px())
                            .border_color(theme::border())
                            .child(div().size(px(6.)).rounded_full().bg(theme::accent()))
                            .child(widgets::mono(10.5).text_color(theme::text_dim()).child("command palette"))
                            .child(div().flex_1())
                            .child(widgets::mono(10.5).text_color(theme::text_dim()).child("esc")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .h(px(44.))
                            .px_4()
                            .border_b(theme::border_px())
                            .border_color(theme::border())
                            .font_family(theme::mono_font())
                            .text_size(px(14.))
                            .text_color(theme::text())
                            .child(div().text_color(theme::accent_ink()).child("~ ›"))
                            .child(div().flex_1().child(self.input.clone())),
                    )
                    .child(div().flex().flex_col().py_1().children(rows))
                    .child(
                        widgets::mono(10.)
                            .flex()
                            .gap_4()
                            .h(px(26.))
                            .items_center()
                            .px_4()
                            .border_t(theme::border_px())
                            .border_color(theme::border())
                            .text_color(theme::text_dim())
                            .child("↑↓ move")
                            .child("↵ run"),
                    ),
            )
            .into_any_element()
    }
}
