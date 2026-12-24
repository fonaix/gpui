#[derive(Default, Clone, Copy)]
pub(super) struct Presentation {
    pub(super) locked: bool,
    pub(super) display_off: bool,
}

impl Presentation {
    // A physical console can be off throughout an interactive remote session.
    pub(super) fn enabled(self) -> bool {
        !self.locked || !self.display_off
    }
}

#[cfg(test)]
mod tests {
    use super::Presentation;

    #[test]
    fn stale_off_allows_loading_and_workspace_frames() {
        let mut state = Presentation {
            display_off: true,
            ..Default::default()
        };
        assert!(state.enabled());
        state.locked = true;
        assert!(!state.enabled());
        state.locked = false;
        assert!(state.enabled());
    }

    #[test]
    fn lock_before_off_and_wake_before_unlock() {
        let mut state = Presentation {
            locked: true,
            display_off: false,
        };
        assert!(state.enabled());
        state.display_off = true;
        assert!(!state.enabled());
        state.display_off = false;
        assert!(state.enabled());
    }
}
