use std::cell::RefCell;

use gpui::{DispatchPhase, ElementId, InteractiveElement, IntoElement, MouseMoveEvent, Styled, canvas};

thread_local! {
    static HOVERED: RefCell<Option<ElementId>> = const { RefCell::new(None) };
    static SEEN: RefCell<Option<ElementId>> = const { RefCell::new(None) };
}

pub fn is(id: &ElementId) -> bool {
    HOVERED.with_borrow(|h| h.as_ref() == Some(id))
}

pub fn track<E: InteractiveElement>(el: E, id: ElementId) -> E {
    el.on_mouse_move(move |_, _, _| {
        SEEN.with_borrow_mut(|s| {
            if s.is_none() {
                *s = Some(id.clone());
            }
        })
    })
}

pub fn commit_layer() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |_, _, window, _| {
            window.on_mouse_event(|_: &MouseMoveEvent, phase, window, _| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let seen = SEEN.with_borrow_mut(Option::take);
                let changed = HOVERED.with_borrow_mut(|h| {
                    if *h == seen {
                        return false;
                    }
                    *h = seen;
                    true
                });
                if changed {
                    window.refresh();
                }
            });
            window.on_mouse_event(|_: &gpui::ScrollEvent, phase, window, _| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                SEEN.with_borrow_mut(Option::take);
                let changed = HOVERED.with_borrow_mut(|h| h.take().is_some());
                if changed {
                    window.refresh();
                }
            });
            window.on_mouse_event(|_: &gpui::MouseExitEvent, phase, window, _| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                SEEN.with_borrow_mut(Option::take);
                let changed = HOVERED.with_borrow_mut(|h| h.take().is_some());
                if changed {
                    window.refresh();
                }
            });
        },
    )
    .absolute()
    .size_0()
}
