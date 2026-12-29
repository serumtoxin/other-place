use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{App, AsyncApp};

/// Mirrors the system reduced-motion preference into GPUI's `App::reduce_motion`.
pub fn init(cx: &mut App) {
    let (tx, mut rx) = unbounded::<bool>();
    if let Some(reduce) = read() {
        cx.set_reduce_motion(reduce);
    }
    watch(tx);
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(reduce) = rx.next().await {
            cx.update(|cx| cx.set_reduce_motion(reduce));
        }
    })
    .detach();
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
fn read() -> Option<bool> {
    use objc::runtime::{BOOL, Object, YES};
    use objc::{class, msg_send, sel, sel_impl};
    unsafe {
        let workspace: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
        let reduce: BOOL = msg_send![workspace, accessibilityDisplayShouldReduceMotion];
        Some(reduce == YES)
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
fn watch(tx: UnboundedSender<bool>) {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    unsafe {
        let name: *mut Object = msg_send![class!(NSString), stringWithUTF8String: c"NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification".as_ptr()];
        let workspace: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
        let center: *mut Object = msg_send![workspace, notificationCenter];
        let queue: *mut Object = msg_send![class!(NSOperationQueue), mainQueue];
        let block = block::ConcreteBlock::new(move |_: *mut Object| {
            if let Some(reduce) = read() {
                tx.unbounded_send(reduce).ok();
            }
        })
        .copy();
        let nil: *mut Object = std::ptr::null_mut();
        let observer: *mut Object =
            msg_send![center, addObserverForName: name object: nil queue: queue usingBlock: &*block];
        if !observer.is_null() {
            let _: *mut Object = msg_send![observer, retain];
        }
    }
}

#[cfg(target_os = "windows")]
fn read() -> Option<bool> {
    use std::ffi::c_void;
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let mut enabled: i32 = 0;
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut enabled as *mut i32 as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_ok().then_some(enabled == 0)
}

#[cfg(target_os = "windows")]
fn watch(tx: UnboundedSender<bool>) {
    use std::sync::OnceLock;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG,
        RegisterClassExW, SPI_SETCLIENTAREAANIMATION, TranslateMessage, WM_SETTINGCHANGE,
        WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSEXW,
    };

    static SENDER: OnceLock<UnboundedSender<bool>> = OnceLock::new();
    if SENDER.set(tx).is_err() {
        return;
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == WM_SETTINGCHANGE && (wparam.0 == 0 || wparam.0 == SPI_SETCLIENTAREAANIMATION.0 as usize) {
            if let (Some(tx), Some(reduce)) = (SENDER.get(), read()) {
                tx.unbounded_send(reduce).ok();
            }
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    let _ = std::thread::Builder::new().name("reduce-motion".into()).spawn(move || unsafe {
        let Ok(module) = GetModuleHandleW(PCWSTR::null()) else { return };
        let class_name: Vec<u16> = "OtherPlaceReduceMotion\0".encode_utf16().collect();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: HINSTANCE::from(module),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            return;
        }
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(class_name.as_ptr()),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(HINSTANCE::from(module)),
            None,
        ) else {
            return;
        };
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, Some(hwnd), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}

#[cfg(target_os = "linux")]
fn read() -> Option<bool> {
    None
}

#[cfg(target_os = "linux")]
fn watch(tx: UnboundedSender<bool>) {
    crate::runtime::rt().spawn(async move {
        if let Err(error) = linux::watch(tx).await {
            log::info!("reduced motion setting unavailable: {error}");
        }
    });
}

#[cfg(target_os = "linux")]
mod linux {
    use futures::StreamExt;
    use futures::channel::mpsc::UnboundedSender;
    use zbus::zvariant::{OwnedValue, Value};

    const APPEARANCE: &str = "org.freedesktop.appearance";
    const REDUCED_MOTION: &str = "reduced-motion";
    const GNOME_INTERFACE: &str = "org.gnome.desktop.interface";
    const ANIMATIONS: &str = "enable-animations";

    pub async fn watch(tx: UnboundedSender<bool>) -> zbus::Result<()> {
        let connection = zbus::Connection::session().await?;
        let proxy = zbus::Proxy::new(
            &connection,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
        )
        .await?;

        match read(&proxy, APPEARANCE, REDUCED_MOTION).await {
            Some(motion) => {
                if let Ok(reduced) = Value::from(motion).downcast::<u32>() {
                    tx.unbounded_send(reduced == 1).ok();
                }
            }
            None => {
                if let Some(animations) = read(&proxy, GNOME_INTERFACE, ANIMATIONS).await
                    && let Ok(enabled) = Value::from(animations).downcast::<bool>()
                {
                    tx.unbounded_send(!enabled).ok();
                }
            }
        }

        let mut changed = proxy.receive_signal("SettingChanged").await?;
        while let Some(message) = changed.next().await {
            let Ok((namespace, key, value)) = message.body().deserialize::<(String, String, OwnedValue)>() else {
                continue;
            };
            if namespace == APPEARANCE && key == REDUCED_MOTION {
                if let Ok(reduced) = Value::from(value).downcast::<u32>() {
                    tx.unbounded_send(reduced == 1).ok();
                }
            } else if namespace == GNOME_INTERFACE && key == ANIMATIONS {
                if let Ok(enabled) = Value::from(value).downcast::<bool>() {
                    tx.unbounded_send(!enabled).ok();
                }
            }
        }
        Ok(())
    }

    async fn read(proxy: &zbus::Proxy<'static>, namespace: &str, key: &str) -> Option<OwnedValue> {
        proxy.call::<_, _, OwnedValue>("Read", &(namespace, key)).await.ok()
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn read() -> Option<bool> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn watch(_tx: UnboundedSender<bool>) {}
