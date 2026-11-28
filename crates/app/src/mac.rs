use gpui::Window;

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
fn ns_window(window: &Window) -> Option<*mut objc::runtime::Object> {
    use objc::runtime::Object;
    use objc::{msg_send, sel, sel_impl};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else { return None };
    let view = appkit.ns_view.as_ptr() as *mut Object;
    let win: *mut Object = unsafe { msg_send![view, window] };
    (!win.is_null()).then_some(win)
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn lock_aspect(window: &Window, w: f64, h: f64) {
    use objc::{msg_send, sel, sel_impl};
    #[repr(C)]
    struct NSSize {
        width: f64,
        height: f64,
    }
    if let Some(win) = ns_window(window) {
        unsafe {
            let _: () = msg_send![win, setContentAspectRatio: NSSize { width: w, height: h }];
        }
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn set_window_buttons_hidden(window: &Window, hidden: bool) {
    use objc::runtime::{BOOL, NO, Object, YES};
    use objc::{msg_send, sel, sel_impl};
    if let Some(win) = ns_window(window) {
        for kind in 0u64..3 {
            unsafe {
                let button: *mut Object = msg_send![win, standardWindowButton: kind];
                if !button.is_null() {
                    let flag: BOOL = if hidden { YES } else { NO };
                    let _: () = msg_send![button, setHidden: flag];
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn manual_window_drag(window: &Window) {
    use objc::runtime::{BOOL, NO, Object, Sel, class_addMethod};
    use objc::{msg_send, sel, sel_impl};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    extern "C" fn cannot_move(_: &Object, _: Sel) -> BOOL {
        NO
    }
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else { return };
    let view = appkit.ns_view.as_ptr() as *mut Object;
    unsafe {
        let class: *const objc::runtime::Class = msg_send![view, class];
        let imp: extern "C" fn(&Object, Sel) -> BOOL = cannot_move;
        class_addMethod(
            class as *mut _,
            sel!(mouseDownCanMoveWindow),
            std::mem::transmute::<extern "C" fn(&Object, Sel) -> BOOL, unsafe extern "C" fn()>(imp),
            b"c@:\0".as_ptr() as *const _,
        );
        extern "C" fn perform_zoom(this: &Object, _: Sel, sender: *mut Object) {
            unsafe {
                let app: *mut Object = msg_send![objc::class!(NSApplication), sharedApplication];
                let event: *mut Object = msg_send![app, currentEvent];
                if !event.is_null() {
                    let kind: u64 = msg_send![event, type];
                    if (kind == 1 || kind == 2) && {
                        let clicks: i64 = msg_send![event, clickCount];
                        clicks >= 2
                    } {
                        return;
                    }
                }
                let _: () = msg_send![super(this, objc::class!(NSWindow)), performZoom: sender];
            }
        }
        let win: *mut Object = msg_send![view, window];
        if !win.is_null() {
            let wclass: *const objc::runtime::Class = msg_send![win, class];
            let imp: extern "C" fn(&Object, Sel, *mut Object) = perform_zoom;
            class_addMethod(
                wclass as *mut _,
                sel!(performZoom:),
                std::mem::transmute::<extern "C" fn(&Object, Sel, *mut Object), unsafe extern "C" fn()>(imp),
                b"v@:@\0".as_ptr() as *const _,
            );
            let sel = sel!(setTitlebarHandlesDoubleClickWhenTransparent:);
            let responds: BOOL = msg_send![win, respondsToSelector: sel];
            if responds != NO {
                let _: () = msg_send![win, setTitlebarHandlesDoubleClickWhenTransparent: NO];
            }
        }
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn drag_window(window: &Window) {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    if let Some(win) = ns_window(window) {
        unsafe {
            let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
            let event: *mut Object = msg_send![app, currentEvent];
            if !event.is_null() {
                let _: () = msg_send![win, performWindowDragWithEvent: event];
            }
        }
    }
}

#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Clone, Copy)]
struct NSPoint {
    x: f64,
    y: f64,
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct NSRect {
    origin: NSPoint,
    size: NSPoint,
}

#[cfg(target_os = "macos")]
thread_local! {
    static HAND_DRAG: std::cell::Cell<Option<(NSPoint, NSPoint)>> = const { std::cell::Cell::new(None) };
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn begin_hand_drag(window: &Window) {
    use objc::{class, msg_send, sel, sel_impl};
    if let Some(win) = ns_window(window) {
        unsafe {
            let mouse: NSPoint = msg_send![class!(NSEvent), mouseLocation];
            let frame: NSRect = msg_send![win, frame];
            HAND_DRAG.with(|d| d.set(Some((mouse, frame.origin))));
        }
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn hand_drag(window: &Window, cx: &mut gpui::App) {
    use objc::{class, msg_send, sel, sel_impl};
    let Some((start, origin)) = HAND_DRAG.with(|d| d.get()) else { return };
    let Some(win) = ns_window(window) else { return };
    let mouse: NSPoint = unsafe { msg_send![class!(NSEvent), mouseLocation] };
    let to = NSPoint { x: origin.x + mouse.x - start.x, y: origin.y + mouse.y - start.y };
    let win = win as usize;
    cx.foreground_executor()
        .spawn(async move {
            let win = win as *mut objc::runtime::Object;
            let _: () = unsafe { msg_send![win, setFrameOrigin: to] };
        })
        .detach();
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn set_dock_icon(png: &'static [u8]) {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    thread_local! {
        static SHOWN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    if SHOWN.with(|s| s.replace(png.as_ptr() as usize)) == png.as_ptr() as usize {
        return;
    }
    unsafe {
        let data: *mut Object = msg_send![class!(NSData), dataWithBytes: png.as_ptr() length: png.len()];
        let image: *mut Object = msg_send![class!(NSImage), alloc];
        let image: *mut Object = msg_send![image, initWithData: data];
        if image.is_null() {
            return;
        }
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, setApplicationIconImage: image];
        let _: () = msg_send![image, release];
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuBarCommand {
    Open,
    Quit,
}

#[cfg(target_os = "macos")]
struct StatusItem {
    item: *mut objc::runtime::Object,
    target: *mut objc::runtime::Object,
}

#[cfg(target_os = "macos")]
thread_local! {
    static STATUS_ITEM: std::cell::RefCell<Option<StatusItem>> = const { std::cell::RefCell::new(None) };
    static ON_COMMAND: std::cell::Cell<Option<fn(MenuBarCommand)>> = const { std::cell::Cell::new(None) };
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
fn menu_target_class() -> &'static objc::runtime::Class {
    use objc::declare::ClassDecl;
    use objc::runtime::{Class, Object, Sel};
    use objc::{class, sel, sel_impl};
    const NAME: &str = "OtherPlaceMenuBarTarget";
    fn command(c: MenuBarCommand) {
        if let Some(f) = ON_COMMAND.get() {
            f(c);
        }
    }
    extern "C" fn open(_: &Object, _: Sel, _: *mut Object) {
        command(MenuBarCommand::Open);
    }
    extern "C" fn quit(_: &Object, _: Sel, _: *mut Object) {
        command(MenuBarCommand::Quit);
    }
    if let Some(class) = Class::get(NAME) {
        return class;
    }
    let mut decl = ClassDecl::new(NAME, class!(NSObject)).expect("menu bar target class");
    unsafe {
        decl.add_method(sel!(openApp:), open as extern "C" fn(&Object, Sel, *mut Object));
        decl.add_method(sel!(quitApp:), quit as extern "C" fn(&Object, Sel, *mut Object));
    }
    decl.register()
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn show_status_item(png: &'static [u8], on_command: fn(MenuBarCommand)) {
    use objc::runtime::{Object, YES};
    use objc::{class, msg_send, sel, sel_impl};
    #[repr(C)]
    struct NSSize {
        width: f64,
        height: f64,
    }
    ON_COMMAND.set(Some(on_command));
    if STATUS_ITEM.with_borrow(|s| s.is_some()) {
        return;
    }
    unsafe {
        let string = |s: &std::ffi::CStr| -> *mut Object { msg_send![class!(NSString), stringWithUTF8String: s.as_ptr()] };
        let bar: *mut Object = msg_send![class!(NSStatusBar), systemStatusBar];
        let item: *mut Object = msg_send![bar, statusItemWithLength: -1.0f64];
        let _: *mut Object = msg_send![item, retain];
        let button: *mut Object = msg_send![item, button];
        let data: *mut Object = msg_send![class!(NSData), dataWithBytes: png.as_ptr() length: png.len()];
        let image: *mut Object = msg_send![class!(NSImage), alloc];
        let image: *mut Object = msg_send![image, initWithData: data];
        if !image.is_null() {
            let _: () = msg_send![image, setSize: NSSize { width: 21., height: 18. }];
            let _: () = msg_send![image, setTemplate: YES];
            let _: () = msg_send![button, setImage: image];
            let _: () = msg_send![image, release];
        }
        let _: () = msg_send![button, setToolTip: string(c"Other Place")];

        let target: *mut Object = msg_send![menu_target_class(), new];
        let menu: *mut Object = msg_send![class!(NSMenu), alloc];
        let menu: *mut Object = msg_send![menu, initWithTitle: string(c"Other Place")];
        let add = |title: &std::ffi::CStr, action, key: &std::ffi::CStr| {
            let entry: *mut Object = msg_send![class!(NSMenuItem), alloc];
            let entry: *mut Object = msg_send![entry, initWithTitle: string(title) action: action keyEquivalent: string(key)];
            let _: () = msg_send![entry, setTarget: target];
            let _: () = msg_send![menu, addItem: entry];
            let _: () = msg_send![entry, release];
        };
        add(c"Open Other Place", sel!(openApp:), c"");
        let separator: *mut Object = msg_send![class!(NSMenuItem), separatorItem];
        let _: () = msg_send![menu, addItem: separator];
        add(c"Quit Other Place", sel!(quitApp:), c"q");
        let _: () = msg_send![item, setMenu: menu];
        let _: () = msg_send![menu, release];
        STATUS_ITEM.with_borrow_mut(|s| *s = Some(StatusItem { item, target }));
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn hide_status_item() {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    let Some(StatusItem { item, target }) = STATUS_ITEM.with_borrow_mut(|s| s.take()) else { return };
    ON_COMMAND.set(None);
    unsafe {
        let bar: *mut Object = msg_send![class!(NSStatusBar), systemStatusBar];
        let _: () = msg_send![bar, removeStatusItem: item];
        let _: () = msg_send![item, release];
        let _: () = msg_send![target, release];
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn set_dock_shown(shown: bool) {
    use objc::runtime::{BOOL, Object};
    use objc::{class, msg_send, sel, sel_impl};
    let policy: i64 = if shown { 0 } else { 1 };
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let _: BOOL = msg_send![app, setActivationPolicy: policy];
    }
}

#[cfg(target_os = "macos")]
#[link(name = "UserNotifications", kind = "framework")]
unsafe extern "C" {}

#[cfg(target_os = "macos")]
static ON_NOTIFICATION_CLICK: std::sync::OnceLock<fn(String)> = std::sync::OnceLock::new();

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
fn in_app_bundle() -> bool {
    use objc::runtime::{BOOL, Object, YES};
    use objc::{class, msg_send, sel, sel_impl};
    unsafe {
        let bundle: *mut Object = msg_send![class!(NSBundle), mainBundle];
        let id: *mut Object = msg_send![bundle, bundleIdentifier];
        let path: *mut Object = msg_send![bundle, bundlePath];
        if id.is_null() || path.is_null() {
            return false;
        }
        let app: BOOL = msg_send![path, hasSuffix: ns_string(".app")];
        app == YES
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
unsafe fn ns_string(s: &str) -> *mut objc::runtime::Object {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    unsafe {
        let string: *mut Object = msg_send![class!(NSString), alloc];
        let string: *mut Object = msg_send![string, initWithBytes: s.as_ptr() length: s.len() encoding: 4usize];
        msg_send![string, autorelease]
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
fn notification_delegate_class() -> &'static objc::runtime::Class {
    use objc::declare::ClassDecl;
    use objc::runtime::{Class, Object, Sel};
    use objc::{class, msg_send, sel, sel_impl};
    const NAME: &str = "OtherPlaceNotificationDelegate";
    extern "C" fn will_present(_: &Object, _: Sel, _: *mut Object, _: *mut Object, handler: *mut Object) {
        let handler = handler as *mut block::Block<(usize,), ()>;
        unsafe { (*handler).call(((1 << 3) | (1 << 4),)) };
    }
    extern "C" fn did_receive(_: &Object, _: Sel, _: *mut Object, response: *mut Object, handler: *mut Object) {
        let handler = handler as *mut block::Block<(), ()>;
        unsafe {
            let notification: *mut Object = msg_send![response, notification];
            let request: *mut Object = msg_send![notification, request];
            let content: *mut Object = msg_send![request, content];
            let info: *mut Object = msg_send![content, userInfo];
            let login: *mut Object = msg_send![info, objectForKey: ns_string("login")];
            if !login.is_null() {
                let utf8: *const std::ffi::c_char = msg_send![login, UTF8String];
                if !utf8.is_null()
                    && let Some(f) = ON_NOTIFICATION_CLICK.get()
                {
                    f(std::ffi::CStr::from_ptr(utf8).to_string_lossy().into_owned());
                }
            }
            (*handler).call(());
        }
    }
    if let Some(class) = Class::get(NAME) {
        return class;
    }
    let mut decl = ClassDecl::new(NAME, class!(NSObject)).expect("notification delegate class");
    unsafe {
        decl.add_method(
            sel!(userNotificationCenter:willPresentNotification:withCompletionHandler:),
            will_present as extern "C" fn(&Object, Sel, *mut Object, *mut Object, *mut Object),
        );
        decl.add_method(
            sel!(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:),
            did_receive as extern "C" fn(&Object, Sel, *mut Object, *mut Object, *mut Object),
        );
    }
    decl.register()
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn init_notifications(on_click: fn(String)) {
    use objc::runtime::{BOOL, Object, YES};
    use objc::{class, msg_send, sel, sel_impl};
    if !in_app_bundle() || ON_NOTIFICATION_CLICK.set(on_click).is_err() {
        return;
    }
    unsafe {
        let center: *mut Object = msg_send![class!(UNUserNotificationCenter), currentNotificationCenter];
        let delegate: *mut Object = msg_send![notification_delegate_class(), new];
        let _: () = msg_send![center, setDelegate: delegate];
        let done = block::ConcreteBlock::new(|granted: BOOL, error: *mut Object| {
            if granted == YES {
                return;
            }
            let why = if error.is_null() {
                "turned off in System Settings → Notifications".to_string()
            } else {
                let text: *mut Object = msg_send![error, localizedDescription];
                let utf8: *const std::ffi::c_char = msg_send![text, UTF8String];
                std::ffi::CStr::from_ptr(utf8).to_string_lossy().into_owned()
            };
            log::info!("notifications: not allowed ({why})");
        })
        .copy();
        let _: () = msg_send![center, requestAuthorizationWithOptions: 1usize << 2 completionHandler: &*done];
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn post_notification(title: &str, body: &str, login: &str) -> bool {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    if ON_NOTIFICATION_CLICK.get().is_none() {
        return false;
    }
    unsafe {
        let content: *mut Object = msg_send![class!(UNMutableNotificationContent), new];
        let _: () = msg_send![content, setTitle: ns_string(title)];
        let _: () = msg_send![content, setBody: ns_string(body)];
        let info: *mut Object = msg_send![class!(NSDictionary), dictionaryWithObject: ns_string(login) forKey: ns_string("login")];
        let _: () = msg_send![content, setUserInfo: info];
        let uuid: *mut Object = msg_send![class!(NSUUID), UUID];
        let id: *mut Object = msg_send![uuid, UUIDString];
        let nil: *mut Object = std::ptr::null_mut();
        let request: *mut Object = msg_send![class!(UNNotificationRequest), requestWithIdentifier: id content: content trigger: nil];
        let center: *mut Object = msg_send![class!(UNUserNotificationCenter), currentNotificationCenter];
        let _: () = msg_send![center, addNotificationRequest: request withCompletionHandler: nil];
        let _: () = msg_send![content, release];
    }
    true
}

#[cfg(not(target_os = "macos"))]
pub fn show_status_item(_: &'static [u8], _: fn(MenuBarCommand)) {}

#[cfg(not(target_os = "macos"))]
pub fn hide_status_item() {}

#[cfg(not(target_os = "macos"))]
pub fn set_dock_shown(_: bool) {}

#[cfg(not(target_os = "macos"))]
pub fn set_dock_icon(_: &'static [u8]) {}

#[cfg(not(target_os = "macos"))]
pub fn manual_window_drag(_: &Window) {}

#[cfg(not(target_os = "macos"))]
pub fn drag_window(window: &Window) {
    window.start_window_move();
}

#[cfg(not(target_os = "macos"))]
pub fn begin_hand_drag(_: &Window) {}

#[cfg(not(target_os = "macos"))]
pub fn hand_drag(_: &Window, _: &mut gpui::App) {}

#[cfg(not(target_os = "macos"))]
pub fn lock_aspect(_: &Window, _: f64, _: f64) {}

#[cfg(not(target_os = "macos"))]
pub fn set_window_buttons_hidden(_: &Window, _: bool) {}
