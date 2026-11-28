use std::sync::OnceLock;
use std::sync::mpsc;

use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::{HSTRING, IInspectable};

const AUMID: &str = super::APP_ID;

const KEEP: usize = 20;

type Toast = (String, String, String);

static ON_CLICK: OnceLock<fn(String)> = OnceLock::new();
static SHOW: OnceLock<mpsc::Sender<Toast>> = OnceLock::new();

pub fn init(on_click: fn(String)) {
    if ON_CLICK.set(on_click).is_err() {
        return;
    }
    let (tx, rx) = mpsc::channel::<Toast>();
    let started = std::thread::Builder::new().name("other-place-toasts".into()).spawn(move || {
        if let Err(e) = unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
            log::warn!("notifications: Windows runtime not started: {e}");
            return;
        }
        if let Err(e) = register() {
            log::warn!("notifications: couldn't register the app with Windows: {e}");
        }
        let mut kept: Vec<ToastNotification> = Vec::new();
        while let Ok((title, body, login)) = rx.recv() {
            match show(&title, &body, login) {
                Ok(toast) => {
                    kept.push(toast);
                    if kept.len() > KEEP {
                        kept.remove(0);
                    }
                }
                Err(e) => log::warn!("notification failed: {e}"),
            }
        }
    });
    match started {
        Ok(_) => {
            let _ = SHOW.set(tx);
        }
        Err(e) => log::warn!("notifications: {e}"),
    }
}

pub fn post(title: &str, body: &str, login: &str) -> bool {
    match SHOW.get() {
        Some(tx) => tx.send((title.to_string(), body.to_string(), login.to_string())).is_ok(),
        None => false,
    }
}

fn register() -> Result<(), String> {
    let key = windows_registry::CURRENT_USER.create(format!(r"Software\Classes\AppUserModelId\{AUMID}")).map_err(|e| e.to_string())?;
    key.set_string("DisplayName", "Other Place").map_err(|e| e.to_string())?;
    if let Some(icon) = icon_path() {
        key.set_string("IconUri", icon).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn icon_path() -> Option<String> {
    let path = crate::storage::cache_dir()?.join("notification-icon.png");
    let png = crate::app_icon::dock_png();
    if std::fs::read(&path).ok().as_deref() != Some(png) {
        std::fs::write(&path, png).ok()?;
    }
    Some(path.to_string_lossy().into_owned())
}

fn show(title: &str, body: &str, login: String) -> windows::core::Result<ToastNotification> {
    let xml = format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual><audio silent="true"/></toast>"#,
        escape(title),
        escape(body)
    );
    let document = XmlDocument::new()?;
    document.LoadXml(&HSTRING::from(xml))?;
    let toast = ToastNotification::CreateToastNotification(&document)?;
    toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, _| {
        if let Some(on_click) = ON_CLICK.get() {
            on_click(login.clone());
        }
        Ok(())
    }))?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?.Show(&toast)?;
    Ok(toast)
}

fn escape(text: &str) -> String {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}
