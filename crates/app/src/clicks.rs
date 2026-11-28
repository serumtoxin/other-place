use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use gpui::{MouseButton, MouseDownEvent};

thread_local! {
    static LAST_BUTTON: Cell<Option<MouseButton>> = const { Cell::new(None) };
    static LEFT_COUNT: Cell<usize> = const { Cell::new(1) };
    static PRESS: Cell<u64> = const { Cell::new(0) };
    static TARGET: Cell<Option<(&'static str, u64)>> = const { Cell::new(None) };
    static DISMISSED: RefCell<Option<(String, u64, Instant)>> = const { RefCell::new(None) };
}

pub fn record(ev: &MouseDownEvent) {
    PRESS.with(|p| p.set(p.get() + 1));
    if ev.button == MouseButton::Left {
        let after_left = LAST_BUTTON.with(|b| b.get()) == Some(MouseButton::Left);
        let count = if ev.click_count >= 2 && after_left { LEFT_COUNT.with(|c| c.get()) + 1 } else { 1 };
        LEFT_COUNT.with(|c| c.set(count));
    }
    LAST_BUTTON.with(|b| b.set(Some(ev.button)));
}

pub fn left_count() -> usize {
    LEFT_COUNT.with(|c| c.get())
}

pub fn double_on(target: &'static str) -> bool {
    let press = PRESS.with(|p| p.get());
    let prev = TARGET.with(|t| t.replace(Some((target, press))));
    left_count() == 2 && prev == Some((target, press - 1))
}

pub fn dismissed(key: impl Into<String>) {
    let press = PRESS.with(|p| p.get());
    DISMISSED.with(|d| *d.borrow_mut() = Some((key.into(), press, Instant::now())));
}

pub fn just_dismissed(key: &str) -> bool {
    let press = PRESS.with(|p| p.get());
    DISMISSED.with(|d| {
        d.borrow().as_ref().is_some_and(|(k, p, at)| k == key && *p == press && at.elapsed() < Duration::from_secs(2))
    })
}
