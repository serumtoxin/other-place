use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct IrcMessage {
    pub tags: HashMap<String, String>,
    pub prefix: Option<String>,
    pub command: String,
    pub params: Vec<String>,
}

impl IrcMessage {
    pub fn parse(line: &str) -> Option<IrcMessage> {
        let mut rest = line.trim_end_matches(['\r', '\n']);
        if rest.is_empty() {
            return None;
        }
        let mut msg = IrcMessage::default();
        if let Some(r) = rest.strip_prefix('@') {
            let (tags, r) = r.split_once(' ')?;
            for tag in tags.split(';') {
                let (k, v) = tag.split_once('=').unwrap_or((tag, ""));
                msg.tags.insert(k.to_string(), unescape_tag(v));
            }
            rest = r.trim_start();
        }
        if let Some(r) = rest.strip_prefix(':') {
            let (prefix, r) = r.split_once(' ').unwrap_or((r, ""));
            msg.prefix = Some(prefix.to_string());
            rest = r.trim_start();
        }
        let (command, mut r) = rest.split_once(' ').unwrap_or((rest, ""));
        msg.command = command.to_string();
        while !r.is_empty() {
            if let Some(trailing) = r.strip_prefix(':') {
                msg.params.push(trailing.to_string());
                break;
            }
            let (p, next) = r.split_once(' ').unwrap_or((r, ""));
            msg.params.push(p.to_string());
            r = next.trim_start();
        }
        Some(msg)
    }

    pub fn tag(&self, key: &str) -> Option<&str> {
        self.tags.get(key).map(|s| s.as_str()).filter(|s| !s.is_empty())
    }

    pub fn nick(&self) -> Option<&str> {
        self.prefix.as_deref().map(|p| p.split('!').next().unwrap_or(p))
    }

    pub fn channel(&self) -> Option<&str> {
        self.params
            .first()
            .and_then(|c| c.strip_prefix('#'))
    }

    pub fn trailing(&self) -> Option<&str> {
        if self.params.len() >= 2 {
            self.params.last().map(|s| s.as_str())
        } else {
            None
        }
    }
}

fn unescape_tag(v: &str) -> String {
    if !v.contains('\\') {
        return v.to_string();
    }
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some(':') => out.push(';'),
                Some('s') => out.push(' '),
                Some('\\') => out.push('\\'),
                Some('r') => out.push('\r'),
                Some('n') => out.push('\n'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BadgeRef {
    pub set: String,
    pub version: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TwitchEmoteRange {
    pub id: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum MessageKind {
    #[default]
    Chat,
    Action,
    UserNotice,
    Notice,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ChatMessage {
    pub id: String,
    pub channel: String,
    pub room_id: Option<String>,
    pub user_id: String,
    pub login: String,
    pub display_name: String,
    pub color: Option<String>,
    pub badges: Vec<BadgeRef>,
    pub text: String,
    pub emotes: Vec<TwitchEmoteRange>,
    pub kind: MessageKind,
    pub system_text: Option<String>,
    pub timestamp_ms: i64,
    pub bits: u32,
    pub first_message: bool,
    pub highlighted: bool,
    pub reply_to: Option<(String, String)>,
    pub reply_parent_id: Option<String>,
    pub thread_id: Option<String>,
    pub source_room_id: Option<String>,
    pub source_id: Option<String>,
    pub historical: bool,
    pub deleted: bool,
    pub notice_id: Option<String>,
    pub gift_group: Option<String>,
    pub gift_count: u32,
    pub gift_recipient: Option<String>,
}

impl ChatMessage {
    pub fn from_irc(msg: &IrcMessage) -> Option<ChatMessage> {
        let kind = match msg.command.as_str() {
            "PRIVMSG" => MessageKind::Chat,
            "USERNOTICE" => MessageKind::UserNotice,
            "NOTICE" => MessageKind::Notice,
            _ => return None,
        };
        let channel = msg.channel().unwrap_or_default().to_string();
        let mut text = msg.trailing().unwrap_or_default().to_string();
        let mut kind = kind;
        if kind == MessageKind::Chat {
            if let Some(action) = text
                .strip_prefix("\u{1}ACTION ")
                .map(|t| t.trim_end_matches('\u{1}').to_string())
            {
                text = action;
                kind = MessageKind::Action;
            }
        }
        let login = msg
            .tag("login")
            .map(|s| s.to_string())
            .or_else(|| msg.nick().map(|s| s.to_string()))
            .unwrap_or_default();
        let display_name = msg
            .tag("display-name")
            .map(|s| s.to_string())
            .unwrap_or_else(|| login.clone());
        let badges = msg
            .tag("badges")
            .map(|b| {
                b.split(',')
                    .filter_map(|p| {
                        let (set, version) = p.split_once('/')?;
                        Some(BadgeRef { set: set.to_string(), version: version.to_string() })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let emotes = msg.tag("emotes").map(parse_emote_tag).unwrap_or_default();
        let timestamp_ms = msg
            .tag("tmi-sent-ts")
            .and_then(|t| t.parse().ok())
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
        let reply_to = match (msg.tag("reply-parent-display-name"), msg.tag("reply-parent-msg-body")) {
            (Some(name), Some(body)) => Some((name.to_string(), body.to_string())),
            _ => None,
        };
        Some(ChatMessage {
            id: msg.tag("id").unwrap_or_default().to_string(),
            channel,
            room_id: msg.tag("room-id").map(|s| s.to_string()),
            user_id: msg.tag("user-id").unwrap_or_default().to_string(),
            login,
            display_name,
            color: msg.tag("color").map(|s| s.to_string()),
            badges,
            text,
            emotes,
            kind,
            system_text: msg.tag("system-msg").map(|s| s.to_string()),
            timestamp_ms,
            bits: msg.tag("bits").and_then(|b| b.parse().ok()).unwrap_or(0),
            first_message: msg.tag("first-msg") == Some("1"),
            highlighted: msg.tag("msg-id") == Some("highlighted-message"),
            reply_to,
            reply_parent_id: msg.tag("reply-parent-msg-id").map(|s| s.to_string()),
            thread_id: msg.tag("reply-thread-parent-msg-id").or(msg.tag("reply-parent-msg-id")).map(|s| s.to_string()),
            source_room_id: msg.tag("source-room-id").map(|s| s.to_string()),
            source_id: msg.tag("source-id").map(|s| s.to_string()),
            historical: msg.tag("historical") == Some("1"),
            deleted: false,
            notice_id: msg.tag("msg-id").map(|s| s.to_string()),
            gift_group: msg.tag("msg-param-community-gift-id").map(|s| s.to_string()),
            gift_count: msg.tag("msg-param-mass-gift-count").and_then(|c| c.parse().ok()).unwrap_or(0),
            gift_recipient: msg.tag("msg-param-recipient-display-name").map(|s| s.to_string()),
        })
    }
}

fn parse_emote_tag(tag: &str) -> Vec<TwitchEmoteRange> {
    let mut out = Vec::new();
    for part in tag.split('/') {
        let Some((id, ranges)) = part.split_once(':') else { continue };
        for r in ranges.split(',') {
            if let Some((a, b)) = r.split_once('-') {
                if let (Ok(start), Ok(end)) = (a.parse(), b.parse()) {
                    out.push(TwitchEmoteRange { id: id.to_string(), start, end });
                }
            }
        }
    }
    out.sort_by_key(|e| e.start);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_privmsg() {
        let line = "@badge-info=subscriber/13;badges=subscriber/12,premium/1;color=#1E90FF;display-name=Foo;emotes=25:0-4,12-16;id=abc;room-id=1;tmi-sent-ts=1000;user-id=42 :foo!foo@foo.tmi.twitch.tv PRIVMSG #chan :Kappa hello Kappa";
        let m = IrcMessage::parse(line).unwrap();
        assert_eq!(m.command, "PRIVMSG");
        let c = ChatMessage::from_irc(&m).unwrap();
        assert_eq!(c.display_name, "Foo");
        assert_eq!(c.badges.len(), 2);
        assert_eq!(c.emotes.len(), 2);
        assert_eq!(c.text, "Kappa hello Kappa");
        assert_eq!(c.channel, "chan");
    }

    #[test]
    fn parses_action() {
        let m = IrcMessage::parse(":a!a@a PRIVMSG #c :\u{1}ACTION waves\u{1}").unwrap();
        let c = ChatMessage::from_irc(&m).unwrap();
        assert_eq!(c.kind, MessageKind::Action);
        assert_eq!(c.text, "waves");
    }
}
