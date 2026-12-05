//! Shared live channel search for the top-bar-style pickers.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AsyncApp, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, StatefulInteractiveElement, Styled, Task, WeakEntity, Window, div, prelude::*,
    px,
};
use twitch::gql::ChannelResult;

use crate::runtime;
use crate::theme;
use crate::widgets;

pub const MAX_RESULTS: usize = 8;
const DEBOUNCE: Duration = Duration::from_millis(250);

#[derive(Default)]
pub struct ChannelSearch {
    results: Vec<ChannelResult>,
    selected: usize,
    moved: bool,
    loading: bool,
    task: Option<Task<()>>,
}

impl ChannelSearch {
    pub fn results(&self) -> &[ChannelResult] {
        &self.results
    }

    pub fn selected(&self) -> Option<usize> {
        self.moved.then_some(self.selected)
    }

    pub fn loading(&self) -> bool {
        self.loading
    }

    pub fn login_at(&self, index: usize) -> Option<String> {
        self.results.get(index).map(|r| r.login.clone())
    }

    pub fn clear(&mut self) {
        self.results.clear();
        self.selected = 0;
        self.moved = false;
        self.loading = false;
        self.task = None;
    }

    pub fn set_results(&mut self, results: Vec<ChannelResult>) {
        self.results = results;
        self.selected = 0;
        self.moved = false;
        self.loading = false;
    }

    pub fn query<T: 'static>(
        &mut self,
        text: &str,
        cx: &mut Context<T>,
        apply: impl Fn(&mut T, Vec<ChannelResult>) + 'static,
    ) {
        let query = normalized(text);
        if query.is_empty() {
            self.clear();
            return;
        }
        self.results.clear();
        self.selected = 0;
        self.moved = false;
        self.loading = true;
        self.task = Some(
            cx.spawn(async move |this: WeakEntity<T>, cx: &mut AsyncApp| {
                cx.background_executor().timer(DEBOUNCE).await;
                let results = runtime::spawn(async move {
                    twitch::gql::search_channels(&runtime::http(), &query).await
                })
                .await
                .unwrap_or_default();
                this.update(cx, |this, cx| {
                    apply(this, results.into_iter().take(MAX_RESULTS).collect());
                    cx.notify();
                })
                .ok();
            }),
        );
    }

    pub fn next(&mut self) -> bool {
        if self.results.is_empty() {
            return false;
        }
        if self.moved {
            self.selected = (self.selected + 1) % self.results.len();
        } else {
            self.moved = true;
            self.selected = 0;
        }
        true
    }

    pub fn prev(&mut self) -> bool {
        if self.results.is_empty() {
            return false;
        }
        if self.moved {
            self.selected = (self.selected + self.results.len() - 1) % self.results.len();
        } else {
            self.moved = true;
            self.selected = self.results.len() - 1;
        }
        true
    }

    /// The channel to act on for the text the user typed. If they explicitly
    /// moved the Up/Down selection, use the highlighted result. Otherwise the
    /// text is authoritative, so an exact channel name still works with Enter.
    pub fn pick(&self, typed: &str) -> Option<String> {
        let typed = normalized(typed);
        if self.moved {
            return self
                .results
                .get(self.selected)
                .map(|r| r.login.clone())
                .or_else(|| (!typed.is_empty()).then_some(typed));
        }
        if !typed.is_empty() {
            return Some(typed);
        }
        self.results.get(self.selected).map(|r| r.login.clone())
    }
}

fn normalized(text: &str) -> String {
    text.trim()
        .trim_start_matches(|c: char| c == '@' || c == '#')
        .to_lowercase()
}

/// Split the input into everything before the current token and the token
/// itself. Chat specs accept `a, b, c`, spaces or `+` between channels.
pub fn last_token(text: &str) -> (&str, &str) {
    let trimmed = text.trim_end();
    let start = trimmed.rfind([',', ' ', '+']).map_or(0, |i| i + 1);
    (&trimmed[..start], &trimmed[start..])
}

/// Replace the token currently being typed with `login`, keeping any earlier
/// channels in the list.
pub fn complete_last_token(text: &str, login: &str) -> String {
    let (prefix, _) = last_token(text);
    let before = prefix
        .trim_end()
        .trim_start_matches(|c: char| c == ',' || c == '+' || c == ' ');
    if before.is_empty() {
        return login.to_string();
    }
    let mut out = before.to_string();
    if out.ends_with(',') || out.ends_with('+') {
        out.push(' ');
    } else {
        out.push_str(", ");
    }
    out.push_str(login);
    out
}

/// One row per channel, styled like the top bar's search results.
pub fn result_rows(
    results: &[ChannelResult],
    selected: Option<usize>,
    id_prefix: &'static str,
    on_pick: impl Fn(&usize, &mut Window, &mut App) + 'static,
) -> Vec<AnyElement> {
    let on_pick = Rc::new(on_pick);
    results
        .iter()
        .enumerate()
        .map(|(i, result)| {
            let live = result.live_viewers.is_some();
            let on_pick = on_pick.clone();
            div()
                .id((id_prefix, i))
                .flex()
                .items_center()
                .gap_2()
                .p_1p5()
                .rounded(theme::radius_sm())
                .cursor_pointer()
                .when(selected == Some(i), |d| d.bg(theme::accent_soft()))
                .hover(|s| s.bg(theme::hover()))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(widgets::live_avatar(result.avatar.clone(), px(28.), live))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            widgets::fit_name("search-result-name", result.display_name.clone())
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text()),
                        )
                        .child(
                            widgets::fit_text(
                                "search-result-detail",
                                match result.live_viewers {
                                    Some(viewers) => {
                                        format!(
                                            "Live · {} · {} viewers",
                                            result.game,
                                            widgets::format_count(viewers)
                                        )
                                    }
                                    None => format!(
                                        "{} followers",
                                        widgets::format_count(result.followers)
                                    ),
                                },
                                1,
                            )
                            .text_xs()
                            .text_color(theme::text_muted()),
                        ),
                )
                .on_click(move |_, window, cx| on_pick(&i, window, cx))
                .into_any_element()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_token_handles_commas_spaces_and_pluses() {
        assert_eq!(last_token("foo, ba"), ("foo, ", "ba"));
        assert_eq!(last_token("foo, ba "), ("foo, ", "ba"));
        assert_eq!(last_token("foo bar"), ("foo ", "bar"));
        assert_eq!(last_token("foo + bar"), ("foo + ", "bar"));
        assert_eq!(last_token("foo,"), ("foo,", ""));
        assert_eq!(last_token(""), ("", ""));
    }

    #[test]
    fn completing_keeps_earlier_channels() {
        assert_eq!(complete_last_token("foo, ba", "bar"), "foo, bar");
        assert_eq!(complete_last_token("foo,", "bar"), "foo, bar");
        assert_eq!(complete_last_token("foo bar", "baz"), "foo, baz");
        assert_eq!(complete_last_token("foo, bar, ", "baz"), "foo, bar, baz");
        assert_eq!(complete_last_token("ba", "bar"), "bar");
        assert_eq!(complete_last_token(", ba", "bar"), "bar");
    }
}
