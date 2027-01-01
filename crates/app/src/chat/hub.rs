use std::collections::HashMap;
use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui::{App, AppContext, AsyncApp, Entity, EventEmitter, Global, WeakEntity};
use twitch::chat::{ChatAuth, ChatClient, ChatEvent};

use crate::runtime;
use crate::state::{AppState, StateEvent};

/// How long the very first chat connection may take before the header alarm starts.
pub const CONNECT_GRACE: Duration = Duration::from_secs(2);

pub struct ChatHub {
    client: ChatClient,
    joined: HashMap<String, usize>,
    pub connected: bool,
    connecting: bool,
    started: Instant,
}

impl EventEmitter<ChatEvent> for ChatHub {}

struct GlobalChatHub(Entity<ChatHub>);
impl Global for GlobalChatHub {}

fn auth_for(state: &AppState) -> Option<ChatAuth> {
    state.token.as_ref().map(|t| ChatAuth { login: t.login.clone(), token: t.access_token.clone() })
}

impl ChatHub {
    pub fn init(cx: &mut App) -> Entity<ChatHub> {
        let app_state = AppState::global(cx);
        let hub = cx.new(|cx| {
            let (client, mut rx) = ChatClient::start(&runtime::handle(), auth_for(app_state.read(cx)));
            cx.spawn(async move |this: WeakEntity<ChatHub>, cx: &mut AsyncApp| {
                while let Some(ev) = rx.next().await {
                    let ok = this.update(cx, |this, cx| {
                        match &ev {
                            ChatEvent::Connected => {
                                this.connected = true;
                                this.connecting = false;
                            }
                            ChatEvent::Disconnected(_) => {
                                this.connected = false;
                                this.connecting = false;
                            }
                            ChatEvent::AuthFailed => {
                                cx.emit(ChatEvent::Notice {
                                    channel: None,
                                    text: "Your Twitch login ran out; renewing it. Chat stays readable meanwhile.".into(),
                                });
                                AppState::global(cx).update(cx, |s, cx| s.renew_login(cx));
                                return;
                            }
                            _ => {}
                        }
                        cx.emit(ev);
                    });
                    if ok.is_err() {
                        break;
                    }
                }
            })
            .detach();
            cx.subscribe(&app_state, |this: &mut ChatHub, state, ev: &StateEvent, cx| {
                if *ev == StateEvent::AuthChanged {
                    this.client.set_auth(auth_for(state.read(cx)));
                }
            })
            .detach();
            ChatHub { client, joined: HashMap::new(), connected: false, connecting: true, started: Instant::now() }
        });
        cx.set_global(GlobalChatHub(hub.clone()));
        hub
    }

    pub fn global(cx: &App) -> Entity<ChatHub> {
        cx.global::<GlobalChatHub>().0.clone()
    }

    /// Time left before a pending first connection should start the disconnect alarm.
    pub fn connect_grace_left(&self) -> Option<Duration> {
        self.connecting.then(|| CONNECT_GRACE.checked_sub(self.started.elapsed())).flatten()
    }

    pub fn try_global(cx: &App) -> Option<Entity<ChatHub>> {
        cx.try_global::<GlobalChatHub>().map(|g| g.0.clone())
    }

    pub fn stop(cx: &mut App) {
        if cx.has_global::<GlobalChatHub>() {
            cx.remove_global::<GlobalChatHub>();
        }
    }

    pub fn join(&mut self, channel: &str) {
        let c = channel.to_lowercase();
        let n = self.joined.entry(c.clone()).or_insert(0);
        *n += 1;
        if *n == 1 {
            self.client.join(&c);
        }
    }

    pub fn part(&mut self, channel: &str) {
        let c = channel.to_lowercase();
        if let Some(n) = self.joined.get_mut(&c) {
            *n -= 1;
            if *n == 0 {
                self.joined.remove(&c);
                self.client.part(&c);
            }
        }
    }

    pub fn echo(&self, channel: &str, text: &str, reply_to: Option<twitch::chat::ReplyTarget>, id: String) {
        self.client.echo(channel, text, reply_to, id);
    }

    pub fn send(&self, channel: &str, text: &str, reply_to: Option<twitch::chat::ReplyTarget>) {
        self.client.send(channel, text, reply_to);
    }

    pub fn reconnect(&self) {
        self.client.reconnect();
    }

}
