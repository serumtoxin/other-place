use std::collections::HashMap;

use gpui::{App, Global};

#[derive(Default)]
pub struct ChatHistory {
    channels: HashMap<String, Vec<String>>,
}

struct GlobalChatHistory(ChatHistory);

impl Global for GlobalChatHistory {}

pub fn init(cx: &mut App) {
    cx.set_global(GlobalChatHistory(ChatHistory::default()));
}

impl ChatHistory {
    pub fn global(cx: &App) -> &Self {
        &cx.global::<GlobalChatHistory>().0
    }

    pub fn global_mut(cx: &mut App) -> &mut Self {
        &mut cx.global_mut::<GlobalChatHistory>().0
    }

    fn key(channel: &str) -> String {
        channel.trim().to_lowercase()
    }

    pub fn push(&mut self, channel: &str, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let entries = self.channels.entry(Self::key(channel)).or_default();
        if entries.last().is_some_and(|last| last == text) {
            return;
        }
        entries.push(text.to_string());
    }

    pub fn entries(&self, channel: &str) -> &[String] {
        self.channels.get(&Self::key(channel)).map(Vec::as_slice).unwrap_or(&[])
    }
}

#[derive(Default)]
pub struct HistoryCursor {
    index: Option<usize>,
    draft: String,
}

impl HistoryCursor {
    pub fn reset(&mut self) {
        self.index = None;
        self.draft.clear();
    }

    pub fn up(&mut self, history: &ChatHistory, channel: &str, current: &str) -> Option<String> {
        let entries = history.entries(channel);
        if entries.is_empty() {
            return None;
        }
        let next = match self.index {
            None => {
                self.draft = current.to_string();
                entries.len() - 1
            }
            Some(index) => index.saturating_sub(1).min(entries.len() - 1),
        };
        self.index = Some(next);
        Some(entries[next].clone())
    }

    pub fn down(&mut self, history: &ChatHistory, channel: &str) -> Option<String> {
        let entries = history.entries(channel);
        let index = self.index?;
        if index + 1 < entries.len() {
            self.index = Some(index + 1);
            Some(entries[index + 1].clone())
        } else {
            self.index = None;
            Some(std::mem::take(&mut self.draft))
        }
    }

    pub fn edited(&mut self) {
        self.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history_with(channel: &str, texts: &[&str]) -> ChatHistory {
        let mut history = ChatHistory::default();
        for text in texts {
            history.push(channel, text);
        }
        history
    }

    #[test]
    fn older_and_newer_walk_the_history() {
        let history = history_with("alpha", &["first", "second", "third"]);
        let mut cursor = HistoryCursor::default();
        assert_eq!(cursor.up(&history, "alpha", ""), Some("third".into()));
        assert_eq!(cursor.up(&history, "alpha", "third"), Some("second".into()));
        assert_eq!(cursor.up(&history, "alpha", "second"), Some("first".into()));
        assert_eq!(cursor.down(&history, "alpha"), Some("second".into()));
        assert_eq!(cursor.down(&history, "alpha"), Some("third".into()));
    }

    #[test]
    fn both_ends_stop() {
        let history = history_with("alpha", &["only"]);
        let mut cursor = HistoryCursor::default();
        assert_eq!(cursor.down(&history, "alpha"), None);
        assert_eq!(cursor.up(&history, "alpha", ""), Some("only".into()));
        assert_eq!(cursor.up(&history, "alpha", "only"), Some("only".into()));
        assert_eq!(cursor.down(&history, "alpha"), Some(String::new()));
        assert_eq!(cursor.down(&history, "alpha"), None);
        assert_eq!(cursor.down(&history, "alpha"), None);
    }

    #[test]
    fn draft_returns_after_the_newest() {
        let history = history_with("alpha", &["one", "two"]);
        let mut cursor = HistoryCursor::default();
        assert_eq!(cursor.up(&history, "alpha", "half typed"), Some("two".into()));
        assert_eq!(cursor.up(&history, "alpha", "two"), Some("one".into()));
        assert_eq!(cursor.down(&history, "alpha"), Some("two".into()));
        assert_eq!(cursor.down(&history, "alpha"), Some("half typed".into()));
        assert_eq!(cursor.up(&history, "alpha", "half typed"), Some("two".into()));
    }

    #[test]
    fn consecutive_repeats_keep_one_entry() {
        let mut history = ChatHistory::default();
        history.push("alpha", "same");
        history.push("alpha", "same");
        history.push("alpha", "same");
        assert_eq!(history.entries("alpha").len(), 1);
        history.push("alpha", "other");
        history.push("alpha", "same");
        assert_eq!(history.entries("alpha").len(), 3);
        assert_eq!(history.entries("alpha")[0], "same");
        assert_eq!(history.entries("alpha")[2], "same");
        history.push("alpha", "   ");
        assert_eq!(history.entries("alpha").len(), 3);
    }

    #[test]
    fn editing_a_recalled_message_makes_it_the_draft() {
        let history = history_with("alpha", &["first", "second", "third"]);
        let mut cursor = HistoryCursor::default();
        assert_eq!(cursor.up(&history, "alpha", "draft"), Some("third".into()));
        assert_eq!(cursor.up(&history, "alpha", "third"), Some("second".into()));
        cursor.edited();
        assert_eq!(cursor.up(&history, "alpha", "second edited"), Some("third".into()));
        assert_eq!(cursor.down(&history, "alpha"), Some("second edited".into()));
    }

    #[test]
    fn two_channels_stay_separate() {
        let mut history = ChatHistory::default();
        history.push("alpha", "only in alpha");
        history.push("beta", "only in beta");
        history.push("alpha", "also alpha");
        assert_eq!(history.entries("alpha"), ["only in alpha", "also alpha"]);
        assert_eq!(history.entries("beta"), ["only in beta"]);
        let mut alpha = HistoryCursor::default();
        let mut beta = HistoryCursor::default();
        assert_eq!(beta.up(&history, "beta", ""), Some("only in beta".into()));
        assert_eq!(beta.up(&history, "beta", "only in beta"), Some("only in beta".into()));
        assert_eq!(beta.down(&history, "beta"), Some(String::new()));
        assert_eq!(alpha.up(&history, "alpha", ""), Some("also alpha".into()));
        assert_eq!(alpha.up(&history, "alpha", "also alpha"), Some("only in alpha".into()));
        assert_eq!(alpha.up(&history, "alpha", "only in alpha"), Some("only in alpha".into()));
        assert_eq!(history.entries("gamma"), Vec::<String>::new());
    }

    #[test]
    fn same_channel_in_two_views_shares_history() {
        let mut history = ChatHistory::default();
        history.push("alpha", "from first view");
        let mut first = HistoryCursor::default();
        let mut second = HistoryCursor::default();
        assert_eq!(second.up(&history, "alpha", "second draft"), Some("from first view".into()));
        assert_eq!(second.down(&history, "alpha"), Some("second draft".into()));
        history.push("alpha", "from second view");
        assert_eq!(first.up(&history, "alpha", "first draft"), Some("from second view".into()));
        assert_eq!(first.up(&history, "alpha", "from second view"), Some("from first view".into()));
        assert_eq!(second.up(&history, "alpha", "second draft"), Some("from second view".into()));
        assert_eq!(first.down(&history, "alpha"), Some("from second view".into()));
        assert_eq!(first.down(&history, "alpha"), Some("first draft".into()));
        assert_eq!(second.down(&history, "alpha"), Some("second draft".into()));
    }

    #[test]
    fn switching_send_to_channel_resets_and_keeps_the_draft() {
        let mut history = ChatHistory::default();
        history.push("alpha", "alpha one");
        history.push("beta", "beta one");
        let mut cursor = HistoryCursor::default();
        assert_eq!(cursor.up(&history, "alpha", "half typed"), Some("alpha one".into()));
        cursor.reset();
        assert_eq!(cursor.up(&history, "beta", "half typed"), Some("beta one".into()));
        assert_eq!(cursor.up(&history, "beta", "beta one"), Some("beta one".into()));
        assert_eq!(cursor.down(&history, "beta"), Some("half typed".into()));
        assert_eq!(cursor.up(&history, "alpha", "half typed"), Some("alpha one".into()));
    }

    #[test]
    fn channel_keys_ignore_case_and_space() {
        let mut history = ChatHistory::default();
        history.push("  Alpha ", "hello");
        assert_eq!(history.entries("alpha"), ["hello"]);
        history.push("ALPHA", "hello");
        assert_eq!(history.entries("alpha").len(), 1);
    }

    #[test]
    fn history_keeps_going_past_a_hundred() {
        let mut history = ChatHistory::default();
        for i in 0..150 {
            history.push("alpha", &format!("message {i}"));
        }
        assert_eq!(history.entries("alpha").len(), 150);
        let mut cursor = HistoryCursor::default();
        let mut text = cursor.up(&history, "alpha", "");
        for _ in 1..150 {
            text = cursor.up(&history, "alpha", text.as_deref().unwrap_or(""));
        }
        assert_eq!(text.as_deref(), Some("message 0"));
    }
}
