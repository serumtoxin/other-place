use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Duration;

use tokio::time::Instant;

use futures::channel::mpsc;
use futures::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::irc::{BadgeRef, ChatMessage, IrcMessage, MessageKind};

const IRC_URL: &str = "wss://irc-ws.chat.twitch.tv:443";

const JOINS_PER_WINDOW: usize = 15;
const JOIN_WINDOW: Duration = Duration::from_secs(10);

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const PING_EVERY: Duration = Duration::from_secs(30);
const PONG_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BACKOFF_SECS: u64 = 10;

#[derive(Default)]
struct JoinLimiter {
    pending: VecDeque<String>,
    sent: VecDeque<Instant>,
}

impl JoinLimiter {
    fn queue(&mut self, channel: String) {
        if !self.pending.contains(&channel) {
            self.pending.push_back(channel);
        }
    }

    fn cancel(&mut self, channel: &str) -> bool {
        let before = self.pending.len();
        self.pending.retain(|c| c != channel);
        self.pending.len() != before
    }

    fn next_slot(&self) -> Instant {
        if self.sent.len() < JOINS_PER_WINDOW {
            Instant::now()
        } else {
            self.sent[self.sent.len() - JOINS_PER_WINDOW] + JOIN_WINDOW
        }
    }

    fn take_ready(&mut self, channels: &HashSet<String>) -> Vec<String> {
        let now = Instant::now();
        while self.sent.front().is_some_and(|t| now.duration_since(*t) >= JOIN_WINDOW) {
            self.sent.pop_front();
        }
        let mut out = Vec::new();
        while self.sent.len() < JOINS_PER_WINDOW {
            let Some(c) = self.pending.pop_front() else { break };
            if channels.contains(&c) {
                self.sent.push_back(now);
                out.push(c);
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReplyTarget {
    pub id: String,
    pub thread_id: Option<String>,
    pub name: String,
    pub body: String,
}

#[derive(Clone, Debug)]
pub struct ChatAuth {
    pub login: String,
    pub token: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoomState {
    pub room_id: Option<String>,
    pub emote_only: bool,
    pub followers_only: Option<i32>,
    pub slow: u32,
    pub subs_only: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UserState {
    pub display_name: String,
    pub color: Option<String>,
    pub badges: Vec<BadgeRef>,
    pub emote_sets: Vec<String>,
    pub is_mod: bool,
}

#[derive(Clone, Debug)]
pub enum ChatEvent {
    Connected,
    Disconnected(String),
    AuthFailed,
    Joined(String),
    Message(ChatMessage),
    ClearChat {
        channel: String,
        user_id: Option<String>,
        duration: Option<u32>,
    },
    ClearMessage {
        channel: String,
        message_id: String,
    },
    RoomState {
        channel: String,
        state: RoomState,
    },
    UserState {
        channel: String,
        state: UserState,
    },
    Notice {
        channel: Option<String>,
        text: String,
    },
}

enum Command {
    Join(String),
    Part(String),
    Send {
        channel: String,
        text: String,
        reply_to: Option<ReplyTarget>,
    },
    SetAuth(Option<ChatAuth>),
    Reconnect,
    Echo { channel: String, text: String, reply_to: Option<ReplyTarget>, id: String },
}

#[derive(Clone)]
pub struct ChatClient {
    tx: mpsc::UnboundedSender<Command>,
}

impl ChatClient {
    pub fn start(
        rt: &tokio::runtime::Handle,
        auth: Option<ChatAuth>,
    ) -> (ChatClient, mpsc::UnboundedReceiver<ChatEvent>) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded();
        let (ev_tx, ev_rx) = mpsc::unbounded();
        rt.spawn(connection_loop(auth, cmd_rx, ev_tx));
        (ChatClient { tx: cmd_tx }, ev_rx)
    }

    pub fn join(&self, channel: &str) {
        let _ = self.tx.unbounded_send(Command::Join(channel.to_lowercase()));
    }

    pub fn part(&self, channel: &str) {
        let _ = self.tx.unbounded_send(Command::Part(channel.to_lowercase()));
    }

    pub fn send(&self, channel: &str, text: &str, reply_to: Option<ReplyTarget>) {
        let _ = self.tx.unbounded_send(Command::Send {
            channel: channel.to_lowercase(),
            text: text.to_string(),
            reply_to,
        });
    }

    pub fn echo(&self, channel: &str, text: &str, reply_to: Option<ReplyTarget>, id: String) {
        let _ = self.tx.unbounded_send(Command::Echo { channel: channel.to_lowercase(), text: text.to_string(), reply_to, id });
    }

    pub fn set_auth(&self, auth: Option<ChatAuth>) {
        let _ = self.tx.unbounded_send(Command::SetAuth(auth));
    }

    pub fn reconnect(&self) {
        let _ = self.tx.unbounded_send(Command::Reconnect);
    }
}

async fn connection_loop(
    mut auth: Option<ChatAuth>,
    mut cmd_rx: mpsc::UnboundedReceiver<Command>,
    events: mpsc::UnboundedSender<ChatEvent>,
) {
    let mut channels: HashSet<String> = HashSet::new();
    let mut backoff = 1u64;
    let mut down = false;
    loop {
        let mut connected = false;
        let result = run_connection(&mut auth, &mut channels, &mut cmd_rx, &events, &mut connected).await;
        if connected {
            down = false;
            backoff = 1;
        }
        let mut wait_secs = backoff;
        match result {
            Ok(Exit::Shutdown) => return,
            Ok(Exit::Reconnect) => wait_secs = 0,
            Err(e) => {
                log::warn!("chat connection error: {e:#}");
                if !down {
                    down = true;
                    let _ = events.unbounded_send(ChatEvent::Disconnected(format!("{e:#}")));
                }
                backoff = (backoff * 2).min(MAX_BACKOFF_SECS);
            }
        }
        if events.is_closed() {
            return;
        }
        let wait = tokio::time::sleep(Duration::from_secs(wait_secs));
        tokio::pin!(wait);
        loop {
            tokio::select! {
                _ = &mut wait => break,
                cmd = cmd_rx.next() => match cmd {
                    None => return,
                    Some(Command::Join(c)) => { channels.insert(c); }
                    Some(Command::Part(c)) => { channels.remove(&c); }
                    Some(Command::SetAuth(a)) => auth = a,
                    Some(Command::Reconnect) => {
                        backoff = 1;
                        break;
                    }
                    Some(Command::Echo { .. }) => {}
                    Some(Command::Send { channel, .. }) => {
                        let _ = events.unbounded_send(ChatEvent::Notice {
                            channel: Some(channel),
                            text: "Not connected to chat, message was not sent.".into(),
                        });
                    }
                }
            }
        }
    }
}

fn echo_own(
    events: &mpsc::UnboundedSender<ChatEvent>,
    a: &ChatAuth,
    user_states: &HashMap<String, UserState>,
    channel: &str,
    text: &str,
    reply_to: Option<&ReplyTarget>,
    id: String,
) {
    let us = user_states.get(channel).cloned().unwrap_or_default();
    let (kind, body) = match text.strip_prefix("/me ") {
        Some(t) => (MessageKind::Action, t.to_string()),
        None => (MessageKind::Chat, text.to_string()),
    };
    if body.starts_with('/') || body.starts_with('.') {
        return;
    }
    let _ = events.unbounded_send(ChatEvent::Message(ChatMessage {
        id,
        channel: channel.to_string(),
        login: a.login.to_lowercase(),
        display_name: if us.display_name.is_empty() { a.login.clone() } else { us.display_name.clone() },
        color: us.color.clone(),
        badges: us.badges.clone(),
        text: body,
        kind,
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
        reply_to: reply_to.map(|r| (r.name.clone(), r.body.clone())),
        reply_parent_id: reply_to.map(|r| r.id.clone()),
        thread_id: reply_to.map(|r| r.thread_id.clone().unwrap_or_else(|| r.id.clone())),
        ..Default::default()
    }));
}

type WsSink = futures::stream::SplitSink<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    WsMessage,
>;
type WsStream = futures::stream::SplitStream<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
>;

async fn handshake(auth: Option<&ChatAuth>) -> anyhow::Result<(WsSink, WsStream)> {
    let (ws, _) = tokio_tungstenite::connect_async(IRC_URL).await?;
    let (mut sink, stream) = ws.split();
    sink.send(WsMessage::text("CAP REQ :twitch.tv/tags twitch.tv/commands twitch.tv/membership"))
        .await?;
    match auth {
        Some(a) => {
            let token = a.token.trim_start_matches("oauth:");
            sink.send(WsMessage::text(format!("PASS oauth:{token}"))).await?;
            sink.send(WsMessage::text(format!("NICK {}", a.login.to_lowercase()))).await?;
        }
        None => {
            let n: u32 = rand::random::<u32>() % 80000 + 10000;
            sink.send(WsMessage::text(format!("NICK justinfan{n}"))).await?;
        }
    }
    Ok((sink, stream))
}

async fn send(sink: &mut WsSink, line: impl Into<String>) -> anyhow::Result<()> {
    tokio::time::timeout(PONG_TIMEOUT, sink.send(WsMessage::text(line.into())))
        .await
        .map_err(|_| anyhow::anyhow!("timed out sending to the chat server"))??;
    Ok(())
}

enum Exit {
    Shutdown,
    Reconnect,
}

async fn run_connection(
    auth: &mut Option<ChatAuth>,
    channels: &mut HashSet<String>,
    cmd_rx: &mut mpsc::UnboundedReceiver<Command>,
    events: &mpsc::UnboundedSender<ChatEvent>,
    connected: &mut bool,
) -> anyhow::Result<Exit> {
    let (mut sink, mut stream) = tokio::time::timeout(CONNECT_TIMEOUT, handshake(auth.as_ref()))
        .await
        .map_err(|_| anyhow::anyhow!("timed out connecting"))??;

    let mut joins = JoinLimiter::default();
    for c in channels.iter() {
        joins.queue(c.clone());
    }
    for c in joins.take_ready(channels) {
        send(&mut sink, format!("JOIN #{c}")).await?;
    }

    let mut user_states: HashMap<String, UserState> = HashMap::new();
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    let mut pong_deadline: Option<Instant> = None;

    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(joins.next_slot()), if !joins.pending.is_empty() => {
                for c in joins.take_ready(channels) {
                    send(&mut sink, format!("JOIN #{c}")).await?;
                }
            }
            _ = ping.tick(), if pong_deadline.is_none() => {
                pong_deadline = Some(Instant::now() + PONG_TIMEOUT);
                send(&mut sink, "PING :tmi.twitch.tv").await?;
            }
            _ = tokio::time::sleep_until(pong_deadline.unwrap_or_else(Instant::now)), if pong_deadline.is_some() => {
                anyhow::bail!("no reply from the chat server");
            }
            cmd = cmd_rx.next() => {
                let Some(cmd) = cmd else { return Ok(Exit::Shutdown) };
                match cmd {
                    Command::Join(c) => {
                        if channels.insert(c.clone()) {
                            joins.queue(c);
                            for c in joins.take_ready(channels) {
                                send(&mut sink, format!("JOIN #{c}")).await?;
                            }
                        }
                    }
                    Command::Part(c) => {
                        if channels.remove(&c) && !joins.cancel(&c) {
                            send(&mut sink, format!("PART #{c}")).await?;
                        }
                    }
                    Command::SetAuth(a) => {
                        *auth = a;
                        return Ok(Exit::Reconnect);
                    }
                    Command::Reconnect => return Ok(Exit::Reconnect),
                    Command::Send { channel, text, reply_to } => {
                        let Some(a) = auth.as_ref() else {
                            let _ = events.unbounded_send(ChatEvent::Notice {
                                channel: Some(channel),
                                text: "Log in to send messages.".into(),
                            });
                            continue;
                        };
                        let text = text.replace(['\r', '\n'], " ");
                        let line = match &reply_to {
                            Some(r) => format!("@reply-parent-msg-id={} PRIVMSG #{channel} :{text}", r.id),
                            None => format!("PRIVMSG #{channel} :{text}"),
                        };
                        log::info!("chat: sending over IRC ({} chars)", text.len());
                        send(&mut sink, line).await?;
                        echo_own(&events, a, &user_states, &channel, &text, reply_to.as_ref(), format!("local-{}", rand::random::<u64>()));
                    }
                    Command::Echo { channel, text, reply_to, id } => {
                        if let Some(a) = auth.as_ref() {
                            echo_own(&events, a, &user_states, &channel, &text, reply_to.as_ref(), id);
                        }
                    }
                }
            }
            frame = stream.next() => {
                let Some(frame) = frame else { anyhow::bail!("connection closed") };
                let text = match frame? {
                    WsMessage::Text(t) => t.to_string(),
                    WsMessage::Close(_) => anyhow::bail!("connection closed by server"),
                    _ => continue,
                };
                for line in text.split("\r\n").filter(|l| !l.is_empty()) {
                    let Some(msg) = IrcMessage::parse(line) else { continue };
                    if msg.command == "NOTICE" {
                        log::info!("chat: {} {:?} {}", msg.command, msg.tag("msg-id"), msg.trailing().unwrap_or_default());
                        let text = msg.trailing().unwrap_or_default().to_lowercase();
                        if auth.is_some() && (text.contains("authentication failed") || text.contains("improperly formatted auth")) {
                            log::warn!("chat: login refused; reconnecting as a guest until the login is renewed");
                            *auth = None;
                            let _ = events.unbounded_send(ChatEvent::AuthFailed);
                            return Ok(Exit::Reconnect);
                        }
                    }
                    match msg.command.as_str() {
                        "PING" => {
                            let arg = msg.params.first().cloned().unwrap_or_default();
                            send(&mut sink, format!("PONG :{arg}")).await?;
                        }
                        "PONG" => pong_deadline = None,
                        "001" => {
                            *connected = true;
                            let _ = events.unbounded_send(ChatEvent::Connected);
                        }
                        "RECONNECT" => return Ok(Exit::Reconnect),
                        _ => {
                            if let Some(ev) = to_event(&msg, &mut user_states) {
                                if events.unbounded_send(ev).is_err() {
                                    return Ok(Exit::Shutdown);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn to_event(msg: &IrcMessage, user_states: &mut HashMap<String, UserState>) -> Option<ChatEvent> {
    let channel = msg.channel().map(|s| s.to_string());
    match msg.command.as_str() {
        "PRIVMSG" | "USERNOTICE" => ChatMessage::from_irc(msg).map(ChatEvent::Message),
        "NOTICE" => Some(ChatEvent::Notice {
            channel,
            text: msg.trailing().unwrap_or_default().to_string(),
        }),
        "CLEARCHAT" => Some(ChatEvent::ClearChat {
            channel: channel?,
            user_id: msg.tag("target-user-id").map(|s| s.to_string()),
            duration: msg.tag("ban-duration").and_then(|d| d.parse().ok()),
        }),
        "CLEARMSG" => Some(ChatEvent::ClearMessage {
            channel: channel?,
            message_id: msg.tag("target-msg-id")?.to_string(),
        }),
        "ROOMSTATE" => Some(ChatEvent::RoomState {
            channel: channel?,
            state: RoomState {
                room_id: msg.tag("room-id").map(|s| s.to_string()),
                emote_only: msg.tag("emote-only") == Some("1"),
                followers_only: msg.tag("followers-only").and_then(|v| v.parse().ok()).filter(|v| *v >= 0),
                slow: msg.tag("slow").and_then(|v| v.parse().ok()).unwrap_or(0),
                subs_only: msg.tag("subs-only") == Some("1"),
            },
        }),
        "USERSTATE" => {
            let channel = channel?;
            let state = UserState {
                display_name: msg.tag("display-name").unwrap_or_default().to_string(),
                color: msg.tag("color").map(|s| s.to_string()),
                badges: msg
                    .tag("badges")
                    .map(|b| {
                        b.split(',')
                            .filter_map(|p| {
                                let (s, v) = p.split_once('/')?;
                                Some(BadgeRef { set: s.into(), version: v.into() })
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                emote_sets: msg
                    .tag("emote-sets")
                    .map(|s| s.split(',').map(|x| x.to_string()).collect())
                    .unwrap_or_default(),
                is_mod: msg.tag("mod") == Some("1"),
            };
            user_states.insert(channel.clone(), state.clone());
            Some(ChatEvent::UserState { channel, state })
        }
        "366" => msg.params.get(1).and_then(|c| c.strip_prefix('#')).map(|c| ChatEvent::Joined(c.to_string())),
        _ => None,
    }
}

pub async fn recent_messages(http: &reqwest::Client, channel: &str, limit: u32) -> anyhow::Result<Vec<ChatMessage>> {
    #[derive(serde::Deserialize)]
    struct Resp {
        messages: Vec<String>,
    }
    let url = format!(
        "https://recent-messages.robotty.de/api/v2/recent-messages/{}?limit={limit}",
        channel.to_lowercase()
    );
    let resp: Resp = http.get(url).send().await?.error_for_status()?.json().await?;
    Ok(resp
        .messages
        .iter()
        .filter_map(|l| IrcMessage::parse(l))
        .filter(|m| m.command == "PRIVMSG" || m.command == "USERNOTICE")
        .filter_map(|m| ChatMessage::from_irc(&m))
        .map(|mut m| {
            m.historical = true;
            m
        })
        .collect())
}

pub const LOGS_IVR_BATCH: usize = 100;
const LOGS_IVR: &str = "https://logs.ivr.fi";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LogMonth {
    pub year: u32,
    pub month: u32,
}

impl LogMonth {
    pub fn start_ms(self) -> i64 {
        use chrono::{NaiveDate, TimeZone, Utc};
        NaiveDate::from_ymd_opt(self.year as i32, self.month, 1)
            .and_then(|d| d.and_hms_opt(0, 0, 0))
            .map(|dt| Utc.from_utc_datetime(&dt).timestamp_millis())
            .unwrap_or(i64::MAX)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogError {
    NotFound,
    OptedOut,
    Failed(String),
}

impl std::fmt::Display for LogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LogError::NotFound => write!(f, "not found"),
            LogError::OptedOut => write!(f, "opted out"),
            LogError::Failed(e) => write!(f, "{e}"),
        }
    }
}

fn log_error_for(status: reqwest::StatusCode) -> LogError {
    match status.as_u16() {
        404 => LogError::NotFound,
        403 => LogError::OptedOut,
        code => LogError::Failed(format!("HTTP {code}")),
    }
}

fn log_url(path: &[&str]) -> Result<url::Url, LogError> {
    let mut url = url::Url::parse(LOGS_IVR).map_err(|e| LogError::Failed(e.to_string()))?;
    url.path_segments_mut().map_err(|_| LogError::Failed("bad logs url".into()))?.extend(path);
    Ok(url)
}

pub async fn log_months(http: &reqwest::Client, channel: &str, user: &str) -> Result<Vec<LogMonth>, LogError> {
    let mut url = log_url(&["list"])?;
    url.query_pairs_mut()
        .append_pair("channel", &channel.to_lowercase())
        .append_pair("user", &user.to_lowercase());
    let resp = http.get(url).send().await.map_err(|e| LogError::Failed(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(log_error_for(resp.status()));
    }
    let body = resp.text().await.map_err(|e| LogError::Failed(e.to_string()))?;
    parse_log_months(&body)
}

pub fn parse_log_months(body: &str) -> Result<Vec<LogMonth>, LogError> {
    #[derive(serde::Deserialize)]
    struct RawMonth {
        year: String,
        month: String,
    }
    #[derive(serde::Deserialize)]
    struct Resp {
        #[serde(rename = "availableLogs", default)]
        available_logs: Vec<RawMonth>,
    }
    let resp: Resp = serde_json::from_str(body).map_err(|e| LogError::Failed(e.to_string()))?;
    let mut months = Vec::new();
    for raw in resp.available_logs {
        let (Ok(year), Ok(month)) = (raw.year.parse::<u32>(), raw.month.parse::<u32>()) else { continue };
        if year > 0 && (1..=12).contains(&month) {
            months.push(LogMonth { year, month });
        }
    }
    months.sort_by(|a, b| (b.year, b.month).cmp(&(a.year, a.month)));
    months.dedup();
    Ok(months)
}

pub async fn log_channels(http: &reqwest::Client) -> Result<HashSet<String>, LogError> {
    let url = log_url(&["channels"])?;
    let resp = http.get(url).send().await.map_err(|e| LogError::Failed(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(log_error_for(resp.status()));
    }
    let body = resp.text().await.map_err(|e| LogError::Failed(e.to_string()))?;
    parse_log_channels(&body)
}

pub fn parse_log_channels(body: &str) -> Result<HashSet<String>, LogError> {
    #[derive(serde::Deserialize)]
    struct Channel {
        name: String,
    }
    #[derive(serde::Deserialize)]
    struct Resp {
        #[serde(default)]
        channels: Vec<Channel>,
    }
    let resp: Resp = serde_json::from_str(body).map_err(|e| LogError::Failed(e.to_string()))?;
    Ok(resp.channels.into_iter().map(|c| c.name.to_lowercase()).filter(|n| !n.is_empty()).collect())
}

pub async fn log_month_raw(
    http: &reqwest::Client,
    channel: &str,
    user: &str,
    month: LogMonth,
    offset: u64,
    limit: usize,
) -> Result<String, LogError> {
    let year = month.year.to_string();
    let mon = month.month.to_string();
    let channel = channel.to_lowercase();
    let user = user.to_lowercase();
    let mut url = log_url(&["channel", &channel, "user", &user, &year, &mon])?;
    url.query_pairs_mut()
        .append_pair("raw", "true")
        .append_pair("reverse", "true")
        .append_pair("limit", &limit.to_string())
        .append_pair("offset", &offset.to_string());
    let resp = http.get(url).send().await.map_err(|e| LogError::Failed(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(log_error_for(resp.status()));
    }
    resp.text().await.map_err(|e| LogError::Failed(e.to_string()))
}

pub fn parse_log_lines(body: &str) -> Vec<ChatMessage> {
    body.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(IrcMessage::parse)
        .filter(|m| m.command == "PRIVMSG" || m.command == "USERNOTICE")
        .filter_map(|m| ChatMessage::from_irc(&m))
        .map(|mut m| {
            m.historical = true;
            m
        })
        .collect()
}

pub fn log_message_key(m: &ChatMessage) -> String {
    if !m.id.is_empty() {
        format!("id:{}", m.id)
    } else {
        format!("t:{}:{}:{}", m.timestamp_ms, m.login.to_lowercase(), m.text)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogPageRequest {
    pub month: LogMonth,
    pub offset: u64,
    pub limit: usize,
}

pub struct LogPager {
    months: Vec<LogMonth>,
    month_ix: usize,
    offset: u64,
    limit: usize,
    before_ms: Option<i64>,
    seen: HashSet<String>,
}

impl LogPager {
    pub fn new(
        mut months: Vec<LogMonth>,
        before_ms: Option<i64>,
        seen: impl IntoIterator<Item = String>,
        limit: usize,
    ) -> Self {
        months.sort_by(|a, b| (b.year, b.month).cmp(&(a.year, a.month)));
        months.dedup();
        let month_ix = match before_ms {
            Some(ms) => months.iter().position(|m| m.start_ms() <= ms).unwrap_or(months.len()),
            None => 0,
        };
        Self { months, month_ix, offset: 0, limit: limit.max(1), before_ms, seen: seen.into_iter().collect() }
    }

    pub fn next_request(&self) -> Option<LogPageRequest> {
        let month = *self.months.get(self.month_ix)?;
        Some(LogPageRequest { month, offset: self.offset, limit: self.limit })
    }

    pub fn is_done(&self) -> bool {
        self.month_ix >= self.months.len()
    }

    fn advance_month(&mut self) {
        self.month_ix += 1;
        self.offset = 0;
    }

    pub fn skip_missing(&mut self) {
        self.advance_month();
    }

    pub fn accept(&mut self, request: &LogPageRequest, body: &str) -> Vec<ChatMessage> {
        debug_assert_eq!(self.next_request().as_ref(), Some(request));
        let raw_lines = body.lines().filter(|l| !l.trim().is_empty()).count();
        let mut accepted = Vec::new();
        for m in parse_log_lines(body) {
            let key = log_message_key(&m);
            if self.seen.contains(&key) {
                continue;
            }
            if self.before_ms.is_some_and(|before| m.timestamp_ms >= before) {
                continue;
            }
            self.seen.insert(key);
            accepted.push(m);
        }
        if let Some(oldest) = accepted.iter().map(|m| m.timestamp_ms).min() {
            self.before_ms = Some(self.before_ms.map_or(oldest, |b| b.min(oldest)));
        }
        accepted.sort_by_key(|m| m.timestamp_ms);
        if raw_lines < request.limit {
            self.advance_month();
        } else {
            self.offset += raw_lines as u64;
        }
        accepted
    }
}

#[cfg(test)]
mod log_tests {
    use super::*;

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("{}/testdata/logs/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    #[test]
    fn parses_available_months_and_channels() {
        let months = parse_log_months(&fixture("list.json")).unwrap();
        assert_eq!(
            months,
            vec![
                LogMonth { year: 2026, month: 10 },
                LogMonth { year: 2026, month: 4 },
                LogMonth { year: 2025, month: 9 },
            ]
        );
        let channels = parse_log_channels(&fixture("channels.json")).unwrap();
        assert!(channels.contains("testchan"));
        assert!(channels.contains("loudmouth"));
        assert!(!channels.contains("ron"));
    }

    #[test]
    fn parses_saved_raw_responses() {
        let apr = parse_log_lines(&fixture("month_2026_4.txt"));
        assert_eq!(apr.len(), 3);
        assert_eq!(apr[0].text, "fourth line");
        assert_eq!(apr[1].text, "third line");
        assert_eq!(apr[2].text, "second line");
        assert_eq!(apr[0].display_name, "Alice");
        assert_eq!(apr[0].login, "alice");
        assert_eq!(apr[0].channel, "testchan");
        assert_eq!(apr[0].user_id, "42");
        assert_eq!(apr[0].color.as_deref(), Some("#1E90FF"));
        assert_eq!(apr[0].timestamp_ms, 1777241464448);
        assert!(apr.iter().all(|m| m.historical));

        let sep = parse_log_lines(&fixture("month_2025_9.txt"));
        assert_eq!(sep.len(), 1);
        assert_eq!(sep[0].kind, MessageKind::UserNotice);
        assert_eq!(sep[0].text, "");
        assert_eq!(sep[0].system_text.as_deref(), Some("Alice gifted a Tier 1 sub to Bob!"));

        let action = parse_log_lines("@tmi-sent-ts=1000;id=a;display-name=Alice :alice!alice@alice PRIVMSG #testchan :\u{1}ACTION waves\u{1}");
        assert_eq!(action.len(), 1);
        assert_eq!(action[0].kind, MessageKind::Action);
        assert_eq!(action[0].text, "waves");
    }

    #[test]
    fn pager_starts_at_month_containing_oldest_message() {
        let months = parse_log_months(&fixture("list.json")).unwrap();
        let pager = LogPager::new(months.clone(), Some(1777241464448), [], 2);
        let req = pager.next_request().unwrap();
        assert_eq!(req.month, LogMonth { year: 2026, month: 4 });
        assert_eq!(req.offset, 0);
        assert_eq!(req.limit, 2);

        let newest = LogPager::new(months.clone(), None, [], 2);
        assert_eq!(newest.next_request().unwrap().month, LogMonth { year: 2026, month: 10 });

        let nothing = LogPager::new(months, Some(1735689600000), [], 2);
        assert!(nothing.is_done());
        assert!(nothing.next_request().is_none());
    }

    #[test]
    fn pager_pages_across_months_without_duplicates() {
        let months = parse_log_months(&fixture("list.json")).unwrap();
        let oct = fixture("month_2026_10.txt");
        let apr = fixture("month_2026_4.txt");
        let sep = fixture("month_2025_9.txt");
        let apr_lines: Vec<&str> = apr.lines().collect();
        let mut pager = LogPager::new(months, Some(1777241500000), ["id:msg-apr-4".to_string()], 2);

        let req = pager.next_request().unwrap();
        assert_eq!((req.month.month, req.offset), (4, 0));
        let page0 = apr_lines[..2].join("\n");
        let first = pager.accept(&req, &page0);
        assert_eq!(first.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), vec!["third line"]);

        let req = pager.next_request().unwrap();
        assert_eq!((req.month.month, req.offset), (4, 2));
        let page1 = apr_lines[2..].join("\n");
        let second = pager.accept(&req, &page1);
        assert_eq!(second.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), vec!["second line"]);
        assert_eq!(pager.next_request().unwrap().offset, 4);

        pager.skip_missing();
        let req = pager.next_request().unwrap();
        assert_eq!((req.month.year, req.month.month, req.offset), (2025, 9, 0));
        let third = pager.accept(&req, &sep);
        assert_eq!(third.len(), 1);
        assert_eq!(third[0].system_text.as_deref(), Some("Alice gifted a Tier 1 sub to Bob!"));
        assert!(pager.is_done());
        assert!(pager.next_request().is_none());
        let _ = oct;
    }

    #[test]
    fn pager_skips_newer_messages_and_hidden_commands() {
        let months = parse_log_months(&fixture("list.json")).unwrap();
        let mut pager = LogPager::new(months, Some(1777241464448), [], 100);
        let req = pager.next_request().unwrap();
        let batch = pager.accept(&req, &fixture("month_2026_4.txt"));
        assert_eq!(batch.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), vec!["second line", "third line"]);
        assert_eq!(pager.next_request().unwrap().month, LogMonth { year: 2025, month: 9 });

        let mut pager = LogPager::new(parse_log_months(&fixture("list.json")).unwrap(), None, [], 100);
        let req = pager.next_request().unwrap();
        let batch = pager.accept(&req, &fixture("month_2026_10.txt"));
        assert_eq!(batch.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), vec!["newer two", "newer one"]);
        assert_eq!(pager.next_request().unwrap().month, LogMonth { year: 2026, month: 4 });
    }
}

#[cfg(test)]
mod join_limiter_tests {
    use super::*;

    #[test]
    fn spreads_joins_under_the_limit() {
        let mut j = JoinLimiter::default();
        let channels: HashSet<String> = (0..20).map(|i| format!("c{i}")).collect();
        for i in 0..20 {
            j.queue(format!("c{i}"));
        }
        assert_eq!(j.take_ready(&channels).len(), JOINS_PER_WINDOW);
        assert!(j.take_ready(&channels).is_empty());
        assert!(j.next_slot() > Instant::now());
        assert_eq!(j.pending.len(), 20 - JOINS_PER_WINDOW);
    }

    #[test]
    fn parted_channels_are_skipped() {
        let mut j = JoinLimiter::default();
        let mut channels: HashSet<String> = ["a", "b"].iter().map(|s| s.to_string()).collect();
        j.queue("a".into());
        j.queue("b".into());
        j.queue("a".into());
        assert!(j.cancel("b"));
        channels.remove("b");
        assert_eq!(j.take_ready(&channels), vec!["a".to_string()]);
        assert!(!j.cancel("a"));
    }
}
