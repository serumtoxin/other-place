use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use futures::StreamExt;
use tokio::sync::OnceCell;
use zbus::zvariant::Value;

use crate::runtime;

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

static ON_CLICK: OnceLock<fn(String)> = OnceLock::new();

type Open = Arc<Mutex<HashMap<u32, String>>>;

struct Bus {
    proxy: zbus::Proxy<'static>,
    open: Open,
}

static BUS: OnceCell<Option<Bus>> = OnceCell::const_new();

pub fn init(on_click: fn(String)) {
    if ON_CLICK.set(on_click).is_ok() {
        runtime::rt().spawn(async {
            bus().await;
        });
    }
}

pub fn post(title: &str, body: &str, login: &str) {
    let (title, body, login) = (title.to_string(), body.to_string(), login.to_string());
    runtime::rt().spawn(async move {
        let Some(bus) = bus().await else { return };
        if let Err(e) = bus.notify(&title, &body, &login).await {
            log::warn!("notification failed: {e}");
        }
    });
}

async fn bus() -> Option<&'static Bus> {
    BUS.get_or_init(|| async {
        match connect().await {
            Ok(bus) => Some(bus),
            Err(e) => {
                log::info!("desktop notifications unavailable: {e}");
                None
            }
        }
    })
    .await
    .as_ref()
}

async fn connect() -> zbus::Result<Bus> {
    let connection = zbus::Connection::session().await?;
    let proxy = zbus::Proxy::new(&connection, SERVICE, PATH, SERVICE).await?;
    let actions = proxy.receive_signal("ActionInvoked").await?;
    let closed = proxy.receive_signal("NotificationClosed").await?;
    let open: Open = Arc::default();
    let listening = open.clone();
    runtime::rt().spawn(async move {
        enum Signal {
            Action(zbus::Message),
            Closed(zbus::Message),
        }
        let mut signals = futures::stream::select(actions.map(Signal::Action), closed.map(Signal::Closed));
        while let Some(signal) = signals.next().await {
            match signal {
                Signal::Action(message) => {
                    let body = message.body();
                    let Ok((id, action)) = body.deserialize::<(u32, String)>() else { continue };
                    if action != "default" {
                        continue;
                    }
                    let login = listening.lock().unwrap().remove(&id);
                    if let (Some(login), Some(on_click)) = (login, ON_CLICK.get()) {
                        on_click(login);
                    }
                }
                Signal::Closed(message) => {
                    let body = message.body();
                    if let Ok((id, _reason)) = body.deserialize::<(u32, u32)>() {
                        listening.lock().unwrap().remove(&id);
                    }
                }
            }
        }
    });
    Ok(Bus { proxy, open })
}

impl Bus {
    async fn notify(&self, title: &str, body: &str, login: &str) -> zbus::Result<()> {
        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("desktop-entry", Value::from(super::APP_ID));
        hints.insert("suppress-sound", Value::from(true));
        let icon = icon_uri();
        let id: u32 = self
            .proxy
            .call("Notify", &("Other Place", 0u32, icon.as_str(), title, body, vec!["default", "Watch"], hints, -1i32))
            .await?;
        let mut open = self.open.lock().unwrap();
        if open.len() >= 200 {
            open.clear();
        }
        open.insert(id, login.to_string());
        Ok(())
    }
}

fn icon_uri() -> String {
    static ICON: OnceLock<String> = OnceLock::new();
    ICON.get_or_init(|| {
        let Some(path) = crate::storage::cache_dir().map(|dir| dir.join("notification-icon.png")) else { return String::new() };
        let png = crate::app_icon::dock_png();
        if std::fs::read(&path).ok().as_deref() != Some(png) && std::fs::write(&path, png).is_err() {
            return String::new();
        }
        url::Url::from_file_path(&path).map(String::from).unwrap_or_default()
    })
    .clone()
}
