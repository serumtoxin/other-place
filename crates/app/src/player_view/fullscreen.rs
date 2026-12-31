use std::time::{Duration, Instant};

const TRANSITION_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FullscreenStep {
    pub toggle: bool,
    pub adopted: Option<bool>,
}

/// Keeps a page's requested fullscreen state in step with the window's native
/// state. Native toggles can land asynchronously (macOS animates the transition,
/// Wayland waits for a configure, Windows applies on the next task), so a request
/// against one still in flight waits for it to land and then toggles back.
/// Fullscreen the system started on its own leaves the page's normal layout
/// alone; only a native exit while the player asked for fullscreen is adopted.
#[derive(Clone, Debug, Default)]
pub(crate) struct FullscreenSync {
    pending: Option<(bool, Instant)>,
}

impl FullscreenSync {
    /// Called after the page has changed its desired state. Returns true when the
    /// window should be toggled now.
    pub(crate) fn requested(&mut self, desired: bool, native: bool, now: Instant) -> bool {
        if self.pending.is_some() || native == desired {
            return false;
        }
        self.pending = Some((desired, now));
        true
    }

    pub(crate) fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Observe the window's native state. Returns whether to toggle the window and
    /// the native state to adopt when the system exited fullscreen on its own.
    pub(crate) fn sync(&mut self, desired: bool, native: bool, now: Instant) -> FullscreenStep {
        if let Some((target, started)) = self.pending {
            if native == target {
                self.pending = None;
                if desired != native {
                    self.pending = Some((desired, now));
                    return FullscreenStep { toggle: true, adopted: None };
                }
                return FullscreenStep::default();
            }
            if now.saturating_duration_since(started) < TRANSITION_TIMEOUT {
                return FullscreenStep::default();
            }
            self.pending = None;
        }
        if desired && !native {
            return FullscreenStep { toggle: false, adopted: Some(false) };
        }
        FullscreenStep::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_and_exit_toggle_once_native_catches_up() {
        let mut sync = FullscreenSync::default();
        let t = Instant::now();
        assert!(sync.requested(true, false, t));
        assert!(!sync.requested(true, false, t));
        assert_eq!(sync.sync(true, false, t), FullscreenStep { toggle: false, adopted: None });
        assert_eq!(sync.sync(true, true, t), FullscreenStep::default());
        assert!(!sync.is_pending());
        assert!(sync.requested(false, true, t));
        assert_eq!(sync.sync(false, true, t), FullscreenStep::default());
        assert_eq!(sync.sync(false, false, t), FullscreenStep::default());
        assert!(!sync.is_pending());
    }

    #[test]
    fn escape_while_entering_flips_back_as_soon_as_the_enter_lands() {
        let mut sync = FullscreenSync::default();
        let t = Instant::now();
        assert!(sync.requested(true, false, t));
        assert!(!sync.requested(false, false, t + Duration::from_millis(100)));
        assert_eq!(sync.sync(false, false, t + Duration::from_millis(150)), FullscreenStep::default());
        assert_eq!(
            sync.sync(false, true, t + Duration::from_millis(300)),
            FullscreenStep { toggle: true, adopted: None }
        );
        assert!(sync.is_pending());
        assert_eq!(sync.sync(false, true, t + Duration::from_millis(350)), FullscreenStep::default());
        assert_eq!(sync.sync(false, false, t + Duration::from_millis(400)), FullscreenStep::default());
        assert!(!sync.is_pending());
    }

    #[test]
    fn reenter_while_leaving_toggles_back_when_the_exit_lands() {
        let mut sync = FullscreenSync::default();
        let t = Instant::now();
        assert!(sync.requested(false, true, t));
        assert!(!sync.requested(true, true, t + Duration::from_millis(50)));
        assert_eq!(
            sync.sync(true, false, t + Duration::from_millis(100)),
            FullscreenStep { toggle: true, adopted: None }
        );
        assert_eq!(sync.sync(true, false, t + Duration::from_millis(120)), FullscreenStep::default());
        assert_eq!(sync.sync(true, true, t + Duration::from_millis(150)), FullscreenStep::default());
        assert!(!sync.is_pending());
    }

    #[test]
    fn system_exit_is_adopted_and_system_entry_is_left_alone() {
        let mut sync = FullscreenSync::default();
        let t = Instant::now();
        assert_eq!(sync.sync(false, true, t), FullscreenStep::default());
        assert_eq!(sync.sync(false, true, t + Duration::from_millis(100)), FullscreenStep::default());
        assert_eq!(
            sync.sync(true, false, t + Duration::from_millis(200)),
            FullscreenStep { toggle: false, adopted: Some(false) }
        );
    }

    #[test]
    fn player_fullscreen_over_system_fullscreen_still_exits_native() {
        let mut sync = FullscreenSync::default();
        let t = Instant::now();
        assert_eq!(sync.sync(false, true, t), FullscreenStep::default());
        assert!(!sync.requested(true, true, t + Duration::from_millis(100)));
        assert_eq!(sync.sync(true, true, t + Duration::from_millis(150)), FullscreenStep::default());
        assert!(sync.requested(false, true, t + Duration::from_millis(200)));
        assert_eq!(sync.sync(false, true, t + Duration::from_millis(250)), FullscreenStep::default());
        assert_eq!(sync.sync(false, false, t + Duration::from_millis(300)), FullscreenStep::default());
        assert!(!sync.is_pending());
    }

    #[test]
    fn an_ignored_exit_keeps_the_normal_layout() {
        let mut sync = FullscreenSync::default();
        let t = Instant::now();
        assert!(sync.requested(true, false, t));
        assert_eq!(sync.sync(true, true, t), FullscreenStep::default());
        assert!(sync.requested(false, true, t));
        assert_eq!(sync.sync(false, true, t + Duration::from_millis(500)), FullscreenStep::default());
        assert_eq!(sync.sync(false, true, t + Duration::from_millis(1600)), FullscreenStep::default());
        assert!(!sync.is_pending());
        assert_eq!(sync.sync(false, true, t + Duration::from_millis(1700)), FullscreenStep::default());
        assert!(!sync.requested(true, true, t + Duration::from_millis(1800)));
    }

    #[test]
    fn a_failed_enter_settles_back_to_windowed() {
        let mut sync = FullscreenSync::default();
        let t = Instant::now();
        assert!(sync.requested(true, false, t));
        assert_eq!(sync.sync(true, false, t + Duration::from_millis(1000)), FullscreenStep::default());
        assert_eq!(
            sync.sync(true, false, t + Duration::from_millis(1600)),
            FullscreenStep { toggle: false, adopted: Some(false) }
        );
        assert!(!sync.is_pending());
    }

    #[test]
    fn a_cancelled_enter_that_never_lands_settles_quietly() {
        let mut sync = FullscreenSync::default();
        let t = Instant::now();
        assert!(sync.requested(true, false, t));
        assert!(!sync.requested(false, false, t + Duration::from_millis(100)));
        assert_eq!(
            sync.sync(false, false, t + Duration::from_millis(1600)),
            FullscreenStep::default()
        );
        assert!(!sync.is_pending());
    }

    #[test]
    fn asking_for_the_native_state_does_not_toggle() {
        let mut sync = FullscreenSync::default();
        let t = Instant::now();
        assert!(!sync.requested(true, true, t));
        assert!(!sync.is_pending());
        assert_eq!(sync.sync(true, true, t), FullscreenStep::default());
    }
}
