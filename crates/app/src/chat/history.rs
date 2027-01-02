use gpui::{App, Global};

#[derive(Default)]
pub struct ChatHistory {
    entries: Vec<String>,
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

    pub fn push(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() || self.entries.last().is_some_and(|last| last == text) {
            return;
        }
        self.entries.push(text.to_string());
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&str> {
        self.entries.get(index).map(String::as_str)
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

    pub fn up(&mut self, history: &ChatHistory, current: &str) -> Option<String> {
        if history.is_empty() {
            return None;
        }
        let next = match self.index {
            None => {
                self.draft = current.to_string();
                history.len() - 1
            }
            Some(index) => index.saturating_sub(1),
        };
        self.index = Some(next);
        history.get(next).map(str::to_string)
    }

    pub fn down(&mut self, history: &ChatHistory) -> Option<String> {
        let index = self.index?;
        if index + 1 < history.len() {
            self.index = Some(index + 1);
            history.get(index + 1).map(str::to_string)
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

    #[test]
    fn older_and_newer_walk_the_history() {
        let mut history = ChatHistory::default();
        for text in ["first", "second", "third"] {
            history.push(text);
        }
        let mut cursor = HistoryCursor::default();
        assert_eq!(cursor.up(&history, ""), Some("third".into()));
        assert_eq!(cursor.up(&history, "third"), Some("second".into()));
        assert_eq!(cursor.up(&history, "second"), Some("first".into()));
        assert_eq!(cursor.down(&history), Some("second".into()));
        assert_eq!(cursor.down(&history), Some("third".into()));
    }

    #[test]
    fn both_ends_stop() {
        let mut history = ChatHistory::default();
        history.push("only");
        let mut cursor = HistoryCursor::default();
        assert_eq!(cursor.down(&history), None);
        assert_eq!(cursor.up(&history, ""), Some("only".into()));
        assert_eq!(cursor.up(&history, "only"), Some("only".into()));
        assert_eq!(cursor.down(&history), Some(String::new()));
        assert_eq!(cursor.down(&history), None);
        assert_eq!(cursor.down(&history), None);
    }

    #[test]
    fn draft_returns_after_the_newest() {
        let mut history = ChatHistory::default();
        history.push("one");
        history.push("two");
        let mut cursor = HistoryCursor::default();
        assert_eq!(cursor.up(&history, "half typed"), Some("two".into()));
        assert_eq!(cursor.up(&history, "two"), Some("one".into()));
        assert_eq!(cursor.down(&history), Some("two".into()));
        assert_eq!(cursor.down(&history), Some("half typed".into()));
        assert_eq!(cursor.up(&history, "half typed"), Some("two".into()));
    }

    #[test]
    fn consecutive_repeats_keep_one_entry() {
        let mut history = ChatHistory::default();
        history.push("same");
        history.push("same");
        history.push("same");
        assert_eq!(history.len(), 1);
        history.push("other");
        history.push("same");
        assert_eq!(history.len(), 3);
        assert_eq!(history.get(0), Some("same"));
        assert_eq!(history.get(2), Some("same"));
        history.push("   ");
        assert_eq!(history.len(), 3);
    }

    #[test]
    fn editing_a_recalled_message_makes_it_the_draft() {
        let mut history = ChatHistory::default();
        for text in ["first", "second", "third"] {
            history.push(text);
        }
        let mut cursor = HistoryCursor::default();
        assert_eq!(cursor.up(&history, "draft"), Some("third".into()));
        assert_eq!(cursor.up(&history, "third"), Some("second".into()));
        cursor.edited();
        assert_eq!(cursor.up(&history, "second edited"), Some("third".into()));
        assert_eq!(cursor.down(&history), Some("second edited".into()));
    }

    #[test]
    fn two_chats_share_one_history() {
        let mut history = ChatHistory::default();
        history.push("from first chat");
        let mut first = HistoryCursor::default();
        let mut second = HistoryCursor::default();
        assert_eq!(second.up(&history, "second draft"), Some("from first chat".into()));
        assert_eq!(second.down(&history), Some("second draft".into()));
        history.push("from second chat");
        assert_eq!(first.up(&history, "first draft"), Some("from second chat".into()));
        assert_eq!(first.up(&history, "from second chat"), Some("from first chat".into()));
        assert_eq!(second.up(&history, "second draft"), Some("from second chat".into()));
        assert_eq!(first.down(&history), Some("from second chat".into()));
        assert_eq!(first.down(&history), Some("first draft".into()));
        assert_eq!(second.down(&history), Some("second draft".into()));
    }

    #[test]
    fn history_keeps_going_past_a_hundred() {
        let mut history = ChatHistory::default();
        for i in 0..150 {
            history.push(&format!("message {i}"));
        }
        assert_eq!(history.len(), 150);
        let mut cursor = HistoryCursor::default();
        let mut text = cursor.up(&history, "");
        for _ in 1..150 {
            text = cursor.up(&history, text.as_deref().unwrap_or(""));
        }
        assert_eq!(text.as_deref(), Some("message 0"));
    }
}
