use crate::messages::{WM_GPUI_NATIVE_DRAG_ENDED, WM_GPUI_POINTER_CANCELLED};
use std::cell::Cell;
use std::rc::Rc;

use gpui_util::ResultExt;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Ole::RevokeDragDrop, SystemServices::*},
        UI::{
            Controls::*,
            HiDpi::*,
            Input::{Ime::*, KeyboardAndMouse::*},
            WindowsAndMessaging::*,
        },
    },
    core::{Owned, PCWSTR, w},
};

use crate::display::WindowsDisplay;
#[cfg(feature = "d3d11")]
use crate::graphics::GraphicsSession;
use crate::keyboard::{
    current_capslock, current_modifiers, flush_pending_dead_key, parse_normal_key,
};
#[cfg(feature = "d3d11")]
use crate::messages::WM_GPUI_GPU_DEVICE_LOST;
use crate::messages::{
    WM_GPUI_FORCE_UPDATE_WINDOW, WM_GPUI_KEYBOARD_LAYOUT_CHANGED, WM_GPUI_PRESENTABILITY_CHANGED,
    WM_GPUI_SHOW_WINDOW_MENU, WM_GPUI_START_WINDOW_DRAG,
};
use crate::system_settings::WheelScrollAmount;
use crate::util::{HiLoWord, logical_point};
use crate::window::{
    CaptionButton, CaptionButtonPress, WindowsWindowInner, WindowsWindowState,
    is_resize_border_hit, is_window_presentable,
};
use gpui::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CaptureReleaseReason {
    MouseUp,
    NativeDrag,
    Cancelled,
}

#[derive(Default)]
pub(crate) struct PointerCaptureState {
    generation: Rc<Cell<usize>>,
    own_generation: Cell<usize>,
    active: Cell<bool>,
    release_reason: Cell<Option<CaptureReleaseReason>>,
    pending_cancel: Cell<Option<(usize, PointerCancelReason)>>,
}

impl PointerCaptureState {
    pub(crate) fn new(generation: Rc<Cell<usize>>) -> Self {
        Self {
            generation,
            ..Self::default()
        }
    }

    fn begin(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.own_generation.set(self.generation.get());
        self.pending_cancel.set(None);
        self.active.set(true);
    }

    fn release(&self, reason: CaptureReleaseReason) -> CaptureReleaseGuard<'_> {
        if reason != CaptureReleaseReason::Cancelled {
            self.active.set(false);
            self.pending_cancel.set(None);
        }
        CaptureReleaseGuard {
            previous: self.release_reason.replace(Some(reason)),
            state: self,
        }
    }

    fn queue_cancel(&self, reason: PointerCancelReason) -> Option<usize> {
        if !self.active.get()
            || self.own_generation.get() != self.generation.get()
            || self.release_reason.get().is_some()
            || self.pending_cancel.get().is_some()
        {
            return None;
        }
        let generation = self.generation.get();
        self.pending_cancel.set(Some((generation, reason)));
        Some(generation)
    }

    fn take_cancel(&self, generation: usize) -> Option<PointerCancelReason> {
        let (pending_generation, reason) = self.pending_cancel.get()?;
        if !self.active.get()
            || self.own_generation.get() != generation
            || self.generation.get() != generation
            || pending_generation != generation
        {
            return None;
        }
        self.pending_cancel.set(None);
        self.active.set(false);
        Some(reason)
    }

    fn has_pending_cancel(&self, generation: usize) -> bool {
        self.active.get()
            && self.own_generation.get() == generation
            && self.generation.get() == generation
            && self
                .pending_cancel
                .get()
                .is_some_and(|(pending, _)| pending == generation)
    }
}

struct CaptureReleaseGuard<'a> {
    state: &'a PointerCaptureState,
    previous: Option<CaptureReleaseReason>,
}

impl Drop for CaptureReleaseGuard<'_> {
    fn drop(&mut self) {
        self.state.release_reason.set(self.previous);
    }
}

const SIZE_MOVE_LOOP_TIMER_ID: usize = 1;

pub(super) fn wheel_scroll_delta(
    shift: bool,
    wheel_notches: f32,
    wheel_scroll_amount: WheelScrollAmount,
) -> ScrollDelta {
    let along_axis = |distance| {
        if shift {
            point(distance, 0.0)
        } else {
            point(0.0, distance)
        }
    };
    match wheel_scroll_amount {
        WheelScrollAmount::Page => ScrollDelta::Pages(along_axis(wheel_notches)),
        WheelScrollAmount::Units(units) => {
            ScrollDelta::Lines(along_axis(wheel_notches * units as f32))
        }
    }
}

fn should_suppress_syschar(wparam: WPARAM, is_iconic: bool) -> bool {
    let ch = wparam.0;
    if ch == VK_SPACE.0 as usize {
        return false;
    }
    if ch == VK_RETURN.0 as usize && is_iconic {
        return false;
    }
    true
}

fn should_suppress_syscommand(wparam: WPARAM, lparam: LPARAM) -> bool {
    let cmd = (wparam.0 & 0xFFF0) as u32;
    cmd == SC_KEYMENU && lparam.0 != VK_SPACE.0 as isize
}

fn mouse_button_from_wparam(wparam: WPARAM) -> Option<MouseButton> {
    match MODIFIERKEYS_FLAGS(wparam.loword() as u32) {
        flags if flags.contains(MK_LBUTTON) => Some(MouseButton::Left),
        flags if flags.contains(MK_RBUTTON) => Some(MouseButton::Right),
        flags if flags.contains(MK_MBUTTON) => Some(MouseButton::Middle),
        flags if flags.contains(MK_XBUTTON1) => {
            Some(MouseButton::Navigate(NavigationDirection::Back))
        }
        flags if flags.contains(MK_XBUTTON2) => {
            Some(MouseButton::Navigate(NavigationDirection::Forward))
        }
        _ => None,
    }
}

fn dispatch_input_to_window(window: &Rc<WindowsWindowInner>, input: PlatformInput) -> Option<bool> {
    let mut callback = window.state.callbacks.input.take()?;
    let handled = !callback(input).propagate;
    window.state.callbacks.input.set(Some(callback));
    Some(handled)
}

impl WindowsWindowInner {
    pub(super) fn handle_msg(
        self: &Rc<Self>,
        handle: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        if matches!(
            msg,
            WM_MOVE
                | WM_SIZE
                | WM_WINDOWPOSCHANGED
                | WM_SHOWWINDOW
                | WM_ACTIVATE
                | WM_DPICHANGED
                | WM_ENABLE
        ) {
            if let Ok(overlay) = self.state.native_overlay.try_borrow() {
                if let Some(overlay) = overlay.as_ref() {
                    overlay.sync();
                }
            }
        }
        match msg {
            crate::native_overlay::WM_NATIVE_CHILD_MOUSE_DOWN => {
                if let Some(mut callback) = self.state.callbacks.native_child_mouse_down.take() {
                    let button = match wparam.0 as u32 {
                        WM_LBUTTONDOWN => MouseButton::Left,
                        WM_RBUTTONDOWN => MouseButton::Right,
                        WM_MBUTTONDOWN => MouseButton::Middle,
                        _ => MouseButton::Navigate(NavigationDirection::Back),
                    };
                    callback(MouseDownEvent {
                        button,
                        position: logical_point(
                            lparam.signed_loword() as f32,
                            lparam.signed_hiword() as f32,
                            self.state.scale_factor.get(),
                        ),
                        modifiers: current_modifiers(),
                        click_count: 1,
                        first_mouse: false,
                    });
                    self.state
                        .callbacks
                        .native_child_mouse_down
                        .set(Some(callback));
                }
                Some(0)
            }

            // `DefWindowProc` answers `MA_NOACTIVATE` for a left click on `HTCAPTION`.
            // The activation is only triggered when `DefWindowProc` handles the following `WM_NCLBUTTONDOWN`.
            // The GPUI event is dispatched in between, so a click handler runs while `active_window` is still
            // whichever window was active before the click. If that handler consumes the
            // press, `DefWindowProc` never sees it, so the window is never activated at all.
            // So, let's eagerly activate the window.
            WM_MOUSEACTIVATE => Some(MA_ACTIVATE as isize),
            WM_ACTIVATE => self.handle_activate_msg(wparam),
            WM_CREATE => self.handle_create_msg(handle),
            WM_MOVE => self.handle_move_msg(handle),
            WM_SIZE => self.handle_size_msg(wparam),
            WM_GETMINMAXINFO => self.handle_get_min_max_info_msg(lparam),
            WM_ENTERSIZEMOVE | WM_ENTERMENULOOP => self.handle_size_move_loop(handle),
            WM_EXITSIZEMOVE | WM_EXITMENULOOP => self.handle_size_move_loop_exit(handle),
            WM_TIMER => self.handle_timer_msg(handle, wparam),
            WM_NCCALCSIZE => self.handle_calc_client_size(handle, wparam, lparam),
            WM_DPICHANGED => self.handle_dpi_changed_msg(handle, wparam, lparam),
            WM_DISPLAYCHANGE => self.handle_display_change_msg(handle),
            WM_NCHITTEST => self.hit_test(
                handle,
                POINT {
                    x: lparam.signed_loword().into(),
                    y: lparam.signed_hiword().into(),
                },
            ),
            WM_THEMECHANGED => self.handle_theme_changed_msg(),
            WM_GPUI_POINTER_CANCELLED => {
                self.handle_pointer_cancelled_msg(wparam, lparam);
                Some(0)
            }
            WM_CAPTURECHANGED => {
                if lparam.0 != handle.0 as isize {
                    self.queue_pointer_cancel(PointerCancelReason::CaptureLost);
                }
                self.handle_capture_changed_msg(handle, lparam)
            }
            WM_CANCELMODE => {
                self.queue_pointer_cancel(PointerCancelReason::CancelMode);
                self.release_pointer_capture(CaptureReleaseReason::Cancelled);
                None
            }
            WM_GPUI_NATIVE_DRAG_ENDED => {
                if wparam.0 == self.resources.validation_number {
                    // Detaching the OLE input queue resets key state. Reconcile
                    // held modifiers before returning input to this window.
                    let mut keyboard = [0_u8; 256];
                    if unsafe { GetKeyboardState(&mut keyboard) }
                        .log_err()
                        .is_some()
                    {
                        for (key, state) in keyboard.iter_mut().enumerate() {
                            let pressed = unsafe { GetAsyncKeyState(key as i32) } < 0;
                            *state = (*state & 1) | if pressed { 0x80 } else { 0 };
                        }
                        unsafe { SetKeyboardState(&keyboard) }.log_err();
                    }
                    if let Some(mut callback) = self.state.callbacks.input.take() {
                        callback(PlatformInput::FileDrop(FileDropEvent::Ended));
                        self.state.callbacks.input.set(Some(callback));
                    }
                }
                Some(0)
            }

            WM_PAINT => self.handle_paint_msg(handle),
            WM_CLOSE => self.handle_close_msg(),
            WM_DESTROY => self.handle_destroy_msg(),
            WM_MOUSEMOVE => self.handle_mouse_move_msg(handle, lparam, wparam),
            WM_INPUT => {
                let pointer_locked = self.state.pointer_lock.borrow().active();
                if pointer_locked
                    && let Some(delta) = crate::pointer_lock::relative_motion(lparam)
                    && let Some(mut callback) = self.state.callbacks.input.take()
                {
                    callback(PlatformInput::PointerLock(PointerLockEvent::Motion {
                        delta,
                    }));
                    self.state.callbacks.input.set(Some(callback));
                }
                // DefWindowProc must clean up foreground WM_INPUT allocations.
                None
            }
            WM_MOUSELEAVE | WM_NCMOUSELEAVE => self.handle_mouse_leave_msg(handle),
            WM_NCMOUSEMOVE => self.handle_nc_mouse_move_msg(handle, lparam),
            // Treat double click as a second single click, since we track the double clicks ourselves.
            // If you don't interact with any elements, this will fall through to the windows default
            // behavior of toggling whether the window is maximized.
            WM_NCLBUTTONDBLCLK | WM_NCLBUTTONDOWN => {
                self.handle_nc_mouse_down_msg(handle, MouseButton::Left, wparam, lparam)
            }
            WM_NCRBUTTONDOWN => {
                self.handle_nc_mouse_down_msg(handle, MouseButton::Right, wparam, lparam)
            }
            WM_NCMBUTTONDOWN => {
                self.handle_nc_mouse_down_msg(handle, MouseButton::Middle, wparam, lparam)
            }
            WM_NCLBUTTONUP => {
                self.handle_nc_mouse_up_msg(handle, MouseButton::Left, wparam, lparam)
            }
            WM_NCRBUTTONUP => {
                self.handle_nc_mouse_up_msg(handle, MouseButton::Right, wparam, lparam)
            }
            WM_NCMBUTTONUP => {
                self.handle_nc_mouse_up_msg(handle, MouseButton::Middle, wparam, lparam)
            }
            WM_LBUTTONDOWN => self.handle_mouse_down_msg(handle, MouseButton::Left, lparam),
            WM_RBUTTONDOWN => self.handle_mouse_down_msg(handle, MouseButton::Right, lparam),
            WM_MBUTTONDOWN => self.handle_mouse_down_msg(handle, MouseButton::Middle, lparam),
            WM_XBUTTONDOWN => {
                self.handle_xbutton_msg(handle, wparam, lparam, Self::handle_mouse_down_msg)
            }
            WM_LBUTTONUP => self.handle_mouse_up_msg(handle, MouseButton::Left, lparam),
            WM_RBUTTONUP => self.handle_mouse_up_msg(handle, MouseButton::Right, lparam),
            WM_MBUTTONUP => self.handle_mouse_up_msg(handle, MouseButton::Middle, lparam),
            WM_XBUTTONUP => {
                self.handle_xbutton_msg(handle, wparam, lparam, Self::handle_mouse_up_msg)
            }
            WM_MOUSEWHEEL => self.handle_mouse_wheel_msg(handle, wparam, lparam),
            WM_MOUSEHWHEEL => self.handle_mouse_horizontal_wheel_msg(handle, wparam, lparam),
            WM_SYSKEYUP => self.handle_syskeyup_msg(wparam, lparam),
            WM_KEYUP => self.handle_keyup_msg(wparam, lparam),
            WM_CHAR => self.handle_char_msg(wparam),
            WM_SYSCHAR => self.handle_syschar_msg(handle, wparam),
            WM_SYSCOMMAND => should_suppress_syscommand(wparam, lparam).then_some(0),
            WM_PASTE => self.handle_paste_msg(),
            WM_IME_STARTCOMPOSITION => self.handle_ime_position(handle),
            WM_IME_COMPOSITION => self.handle_ime_composition(handle, lparam),
            WM_SETCURSOR => self.handle_set_cursor(handle, wparam, lparam),
            WM_SETTINGCHANGE => self.handle_system_settings_changed(handle, wparam, lparam),
            WM_KILLFOCUS => {
                // Clear both our marker and Win32's thread-local dead-key state before another
                // window can receive keyboard input.
                flush_pending_dead_key();
                None
            }
            WM_INPUTLANGCHANGE => self.handle_input_language_changed(),
            WM_SHOWWINDOW => self.handle_window_visibility_changed(handle, wparam),
            DM_POINTERHITTEST => self.handle_dm_pointer_hit_test(wparam),
            WM_GETOBJECT => self.handle_wm_getobject(wparam, lparam),
            WM_GPUI_PRESENTABILITY_CHANGED => self.handle_presentability_changed(wparam),
            WM_GPUI_FORCE_UPDATE_WINDOW | WM_GPUI_SHOW_WINDOW_MENU | WM_GPUI_START_WINDOW_DRAG => {
                self.handle_gpui_events(handle, msg, wparam, lparam)
            }
            #[cfg(feature = "d3d11")]
            WM_GPUI_GPU_DEVICE_LOST => self.handle_gpui_events(handle, msg, wparam, lparam),
            _ => None,
        }
    }

    fn handle_move_msg(self: &Rc<Self>, handle: HWND) -> Option<isize> {
        self.state.sync_geometry();
        // WM_MOVE can precede WM_SIZE, so the previous client size can't locate the new window.
        // SAFETY: This is the live HWND receiving WM_MOVE.
        let monitor = unsafe { MonitorFromWindow(handle, MONITOR_DEFAULTTONULL) };
        if !monitor.is_invalid() && self.state.display.get().handle != monitor {
            self.set_display(WindowsDisplay::new(
                WindowsDisplay::display_id_for_monitor(monitor),
            )?);
        }
        self.state.notify_moved();
        Some(0)
    }

    fn handle_get_min_max_info_msg(&self, lparam: LPARAM) -> Option<isize> {
        let min_size = self.state.min_size?;
        let scale_factor = self.state.scale_factor.get();
        let boarder_offset = &self.state.border_offset;

        unsafe {
            let minmax_info = &mut *(lparam.0 as *mut MINMAXINFO);
            minmax_info.ptMinTrackSize.x = min_size.width.scale(scale_factor).as_f32() as i32
                + boarder_offset.width_offset.get();
            minmax_info.ptMinTrackSize.y = min_size.height.scale(scale_factor).as_f32() as i32
                + boarder_offset.height_offset.get();
        }
        Some(0)
    }

    fn handle_size_msg(self: &Rc<Self>, wparam: WPARAM) -> Option<isize> {
        // Minimizing and restoring both arrive as `WM_SIZE`; the deferred report
        // reads `IsIconic` at delivery, so one call covers both directions.
        self.report_visibility();

        // Don't resize the renderer when the window is minimized, but record that it was minimized so
        // that on restore the swap chain can be recreated via `update_drawable_size_even_if_unchanged`.
        if wparam.0 == SIZE_MINIMIZED as usize {
            self.state
                .restore_from_minimized
                .set(self.state.callbacks.request_frame.take());
            return Some(0);
        }

        let restore = self.state.restore_from_minimized.take();
        let should_resize_renderer = restore.is_none();
        if let Some(restore_from_minimized) = restore {
            self.state
                .callbacks
                .request_frame
                .set(Some(restore_from_minimized));
        }

        self.handle_size_change(should_resize_renderer);
        Some(0)
    }

    fn handle_size_change(&self, should_resize_renderer: bool) {
        let Some(device_size) = self.state.sync_geometry() else {
            return;
        };
        if should_resize_renderer {
            self.state.renderer.borrow_mut().resize(device_size);
        }
        if let Some(mut callback) = self.state.callbacks.resize.take() {
            callback(self.state.content_size(), self.state.scale_factor.get());
            self.state.callbacks.resize.set(Some(callback));
        }
    }

    fn handle_size_move_loop(&self, handle: HWND) -> Option<isize> {
        unsafe {
            let ret = SetTimer(
                Some(handle),
                SIZE_MOVE_LOOP_TIMER_ID,
                USER_TIMER_MINIMUM,
                None,
            );
            if ret == 0 {
                log::error!(
                    "unable to create timer: {}",
                    std::io::Error::last_os_error()
                );
            }
        }
        None
    }

    fn handle_size_move_loop_exit(&self, handle: HWND) -> Option<isize> {
        unsafe {
            KillTimer(Some(handle), SIZE_MOVE_LOOP_TIMER_ID).log_err();
        }
        None
    }

    fn handle_timer_msg(&self, handle: HWND, wparam: WPARAM) -> Option<isize> {
        if wparam.0 == SIZE_MOVE_LOOP_TIMER_ID {
            if let Some(platform) = self.resources.platform.upgrade() {
                platform.drain_during_resize();
            }
            self.handle_paint_msg(handle)
        } else {
            None
        }
    }

    fn handle_paint_msg(&self, handle: HWND) -> Option<isize> {
        self.draw_window(handle, false)
    }

    fn handle_close_msg(&self) -> Option<isize> {
        if let Some(mut callback) = self.state.callbacks.should_close.take() {
            let should_close = callback();
            self.state.callbacks.should_close.set(Some(callback));
            if !should_close {
                return Some(0);
            }
        }

        self.modal_owner.close_requested(self.hwnd, true);
        // DefWindowProcW would destroy the HWND before GPUI processes the close.
        // Leave native destruction to WindowsWindow::drop.
        if let Some(callback) = self.state.callbacks.close.take() {
            callback();
        }
        Some(0)
    }

    fn handle_destroy_msg(&self) -> Option<isize> {
        self.destroyed.set(true);
        self.unregister();
        // SAFETY: WM_DESTROY runs while the HWND is still valid, including when
        // Windows destroys owned windows without going through WindowsWindow::drop.
        unsafe { RevokeDragDrop(self.hwnd) }.log_err();
        let callback = { self.state.callbacks.close.take() };
        self.modal_owner
            .release(self.hwnd, crate::modal_owner::RestoreStage::Destroy);
        if let Some(callback) = callback {
            callback();
        }
        Some(0)
    }

    fn handle_mouse_move_msg(&self, handle: HWND, lparam: LPARAM, wparam: WPARAM) -> Option<isize> {
        if self.state.pointer_lock.borrow().active() {
            return Some(0);
        }
        self.start_tracking_mouse(handle, TME_LEAVE);

        if let Some((target, target_handle, position)) = self.internal_drag_target(handle, lparam) {
            target.start_tracking_mouse(target_handle, TME_LEAVE);
            target.restore_cursor_after_hide();
            let input = PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: mouse_button_from_wparam(wparam),
                modifiers: current_modifiers(),
            });
            if let Some(handled) = dispatch_input_to_window(&target, input) {
                return Some(if handled { 0 } else { 1 });
            }
        }

        let x = lparam.signed_loword() as f32;
        let y = lparam.signed_hiword() as f32;
        let scale_factor = self.state.scale_factor.get();
        let new_position = logical_point(x, y, scale_factor);

        let pressed_button = mouse_button_from_wparam(wparam);

        // Suppress synthetic WM_MOUSEMOVE events that Windows fires when a window
        // repaints under the cursor (e.g. command palette opening). These are not
        // real mouse movements and should not move the editor cursor or clobber
        // selections. A real move always has a different position OR a button held.
        if pressed_button.is_none() && new_position == self.state.mouse_position.get() {
            return Some(1);
        }
        self.restore_cursor_after_hide();
        self.state.mouse_position.set(new_position);

        let Some(mut func) = self.state.callbacks.input.take() else {
            return Some(1);
        };

        let input = PlatformInput::MouseMove(MouseMoveEvent {
            position: new_position,
            pressed_button,
            modifiers: current_modifiers(),
        });
        let handled = !func(input).propagate;
        self.state.callbacks.input.set(Some(func));
        if handled { Some(0) } else { Some(1) }
    }

    fn handle_mouse_leave_msg(&self, handle: HWND) -> Option<isize> {
        self.state.mouse_tracking.set(false);
        // WM_MOUSELEAVE is sent when the mouse moves between the client and non-client area.
        // GPUI handles input in both, so it shouldn't count as leaving the window.
        let mut cursor = POINT::default();
        if unsafe { GetCursorPos(&mut cursor) }.is_ok()
            && unsafe { WindowFromPoint(cursor) } == handle
        {
            return Some(0);
        }
        self.state.hovered.set(false);
        // The next window's `WM_SETCURSOR` picks its own cursor, so we just clear
        // the flag for tight `is_cursor_visible()` semantics.
        if let Some(platform) = self.resources.platform.upgrade() {
            platform.restore_cursor_visibility();
        }
        // Closing a window hides its HWND, which can report that the mouse left
        // before the queued destruction runs. GPUI has already removed the window.
        if !self.is_registered() {
            return Some(0);
        }
        if let Some(mut callback) = self.state.callbacks.hovered_status_change.take() {
            callback(false);
            self.state
                .callbacks
                .hovered_status_change
                .set(Some(callback));
        }
        if let Some(mut func) = self.state.callbacks.input.take() {
            func(PlatformInput::MouseExited(MouseExitEvent {
                position: self.state.mouse_position.get(),
                pressed_button: None,
                modifiers: current_modifiers(),
            }));
            self.state.callbacks.input.set(Some(func));
        }

        Some(0)
    }

    fn handle_syskeyup_msg(&self, wparam: WPARAM, lparam: LPARAM) -> Option<isize> {
        let virtual_key = VIRTUAL_KEY(wparam.loword());
        let suppress_system_menu = matches!(virtual_key, VK_MENU | VK_LMENU | VK_RMENU | VK_F10);

        let Some(input) = handle_key_event(wparam, lparam, &self.state, false, |keystroke, _| {
            PlatformInput::KeyUp(KeyUpEvent { keystroke })
        }) else {
            return suppress_system_menu.then_some(0);
        };
        let Some(mut func) = self.state.callbacks.input.take() else {
            return suppress_system_menu.then_some(0);
        };

        func(input);
        self.state.callbacks.input.set(Some(func));

        // Always return 0 to indicate that the message was handled, so we could properly handle `ModifiersChanged` event.
        Some(0)
    }

    // It's a known bug that you can't trigger `ctrl-shift-0`. See:
    // https://superuser.com/questions/1455762/ctrl-shift-number-key-combination-has-stopped-working-for-a-few-numbers
    pub(crate) fn handle_keydown_msg(&self, wparam: WPARAM, lparam: LPARAM) -> Option<isize> {
        let mut prefer_character_input = false;
        let Some(input) = handle_key_event(
            wparam,
            lparam,
            &self.state,
            true,
            |keystroke, prefers_platform_text| {
                prefer_character_input = prefers_platform_text;
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke,
                    is_held: lparam.0 & (0x1 << 30) > 0,
                    prefer_character_input: prefers_platform_text,
                })
            },
        ) else {
            return Some(1);
        };

        let Some(mut func) = self.state.callbacks.input.take() else {
            return Some(1);
        };

        let handled = !func(input).propagate;

        self.state.callbacks.input.set(Some(func));

        // The view took the composition text itself, so `TranslateMessage` never runs for this
        // keystroke. Drop the dead key state it would have consumed, or the dead key composes
        // with every following keystroke as well.
        if handled && prefer_character_input {
            flush_pending_dead_key();
        }

        if handled { Some(0) } else { Some(1) }
    }

    fn handle_keyup_msg(&self, wparam: WPARAM, lparam: LPARAM) -> Option<isize> {
        let Some(input) = handle_key_event(wparam, lparam, &self.state, false, |keystroke, _| {
            PlatformInput::KeyUp(KeyUpEvent { keystroke })
        }) else {
            return Some(1);
        };

        let Some(mut func) = self.state.callbacks.input.take() else {
            return Some(1);
        };

        let handled = !func(input).propagate;
        self.state.callbacks.input.set(Some(func));

        if handled { Some(0) } else { Some(1) }
    }

    fn handle_char_msg(&self, wparam: WPARAM) -> Option<isize> {
        let input = self.parse_char_message(wparam)?;
        self.with_input_handler(|input_handler| {
            input_handler.replace_text_in_range(None, &input);
        });

        Some(0)
    }

    fn handle_syschar_msg(&self, handle: HWND, wparam: WPARAM) -> Option<isize> {
        // SAFETY: `handle` is this window, live while its own message is dispatched; `IsIconic`
        // only reads its state.
        let is_iconic = unsafe { IsIconic(handle).as_bool() };
        should_suppress_syschar(wparam, is_iconic).then_some(0)
    }

    fn handle_paste_msg(self: &Rc<Self>) -> Option<isize> {
        let focus_id = self.with_input_handler(|handler| handler.focus_id())??;
        let item = self.resources.platform.upgrade()?.read_from_clipboard()?;

        // WM_PASTE can be sent while App is mutably borrowed, so defer both the query and the edit
        // and check that the original field still has focus before pasting.
        let this = Rc::downgrade(self);
        self.resources
            .executor
            .spawn(async move {
                let Some(this) = this.upgrade() else { return };
                this.with_input_handler(|handler| {
                    if handler.focus_id() == Some(focus_id)
                        && handler.query_accepts_focused_text_input()
                    {
                        handler.paste(item);
                    }
                });
            })
            .detach();
        Some(0)
    }

    fn handle_mouse_down_msg(
        &self,
        handle: HWND,
        button: MouseButton,
        lparam: LPARAM,
    ) -> Option<isize> {
        self.state.pending_caption_cancel.set(None);
        // SAFETY: The receiving HWND belongs to this UI thread.
        self.state.pointer_capture.begin();
        unsafe { SetCapture(handle) };

        let Some(mut func) = self.state.callbacks.input.take() else {
            return Some(1);
        };
        let x = lparam.signed_loword();
        let y = lparam.signed_hiword();
        let physical_point = point(DevicePixels(x as i32), DevicePixels(y as i32));
        let click_count = self.state.click_state.update(button, physical_point);
        let scale_factor = self.state.scale_factor.get();

        let input = PlatformInput::MouseDown(MouseDownEvent {
            button,
            position: logical_point(x as f32, y as f32, scale_factor),
            modifiers: current_modifiers(),
            click_count,
            first_mouse: false,
        });
        let handled = !func(input).propagate;
        self.state.callbacks.input.set(Some(func));

        if handled { Some(0) } else { Some(1) }
    }

    fn handle_mouse_up_msg(
        &self,
        handle: HWND,
        button: MouseButton,
        lparam: LPARAM,
    ) -> Option<isize> {
        // A button-up already in the native queue must not accept a drop after
        // unexpected capture loss. Keep its posted cancellation authoritative.
        if self
            .state
            .pointer_capture
            .has_pending_cancel(self.state.pointer_capture.own_generation.get())
        {
            self.release_pointer_capture(CaptureReleaseReason::Cancelled);
            return Some(0);
        }
        // Client presses take the capture too; keep it while a caption press
        // still owns it.
        if !self.state.caption_button_press.get().is_held() {
            // SAFETY: Release the client press's capture on the receiving UI thread.
            self.release_pointer_capture(CaptureReleaseReason::MouseUp);
            if let Some((target, _, position)) = self.internal_drag_target(handle, lparam) {
                let modifiers = current_modifiers();
                dispatch_input_to_window(
                    &target,
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position,
                        pressed_button: Some(button),
                        modifiers,
                    }),
                );
                let input = PlatformInput::MouseUp(MouseUpEvent {
                    button,
                    position,
                    modifiers,
                    click_count: self.state.click_state.current_count.get(),
                });
                if let Some(handled) = dispatch_input_to_window(&target, input) {
                    return Some(if handled { 0 } else { 1 });
                }
            }
        }

        let position = POINT {
            x: lparam.signed_loword().into(),
            y: lparam.signed_hiword().into(),
        };
        self.mouse_up(handle, button, position, None)
    }

    /// Ends a mouse press, completing a held caption button when the release
    /// lands on it and the app did not handle the release itself.
    ///
    /// `position` is in client coordinates and `nc_hit` is the non-client hit
    /// test for a release that arrived as `WM_NC*BUTTONUP`.
    fn mouse_up(
        &self,
        handle: HWND,
        button: MouseButton,
        position: POINT,
        nc_hit: Option<u32>,
    ) -> Option<isize> {
        let press = if button == MouseButton::Left {
            self.state.pending_caption_cancel.set(None);
            self.state.caption_button_press.take()
        } else {
            CaptionButtonPress::Idle
        };

        let click_count = match nc_hit {
            Some(_) => 1,
            None => self.state.click_state.current_count.get(),
        };
        let logical_position = logical_point(
            position.x as f32,
            position.y as f32,
            self.state.scale_factor.get(),
        );
        let result = self.dispatch_mouse_up(button, logical_position, click_count);
        if !press.is_held() {
            return if result.is_some_and(|result| !result.propagate) {
                Some(0)
            } else {
                nc_hit.is_none().then_some(1)
            };
        }

        // SAFETY: The input callback may have transferred capture to another window.
        if unsafe { GetCapture() } != handle {
            return Some(0);
        }
        // SAFETY: This window owns capture and the press has already been taken.
        unsafe { ReleaseCapture().log_err() };

        let CaptionButtonPress::Held(pressed) = press else {
            return Some(0);
        };
        if !result.is_some_and(|result| result.propagate) || self.destroyed.get() {
            return Some(0);
        }
        // MouseUp updates GPUI's hitboxes before we resolve the native resize border.
        let released_on = nc_hit.or_else(|| {
            let mut screen = position;
            // SAFETY: The message's HWND is live and screen is writable.
            if !unsafe { ClientToScreen(handle, &mut screen) }.as_bool() {
                return None;
            }
            self.hit_test(handle, screen).map(|hit| hit as u32)
        });
        if released_on.and_then(CaptionButton::from_hit) == Some(pressed) {
            self.finish_caption_button_press(handle, pressed);
        }
        Some(0)
    }

    fn dispatch_mouse_up(
        &self,
        button: MouseButton,
        position: Point<Pixels>,
        click_count: usize,
    ) -> Option<DispatchEventResult> {
        let mut func = self.state.callbacks.input.take()?;
        let result = func(PlatformInput::MouseUp(MouseUpEvent {
            button,
            position,
            modifiers: current_modifiers(),
            click_count,
        }));
        self.state.callbacks.input.set(Some(func));
        Some(result)
    }

    fn internal_drag_target(
        &self,
        source: HWND,
        lparam: LPARAM,
    ) -> Option<(Rc<WindowsWindowInner>, HWND, Point<Pixels>)> {
        if !self.state.internal_drag_active.get() {
            return None;
        }
        let mut screen_point = POINT {
            x: lparam.signed_loword().into(),
            y: lparam.signed_hiword().into(),
        };
        if !unsafe { ClientToScreen(source, &mut screen_point) }.as_bool() {
            return None;
        }
        let hovered = unsafe { WindowFromPoint(screen_point) };
        if hovered.is_invalid() {
            return None;
        }
        let target_handle = unsafe { GetAncestor(hovered, GA_ROOT) };
        if target_handle.is_invalid() || target_handle == source {
            return None;
        }
        let target = self.resources.registry.get(target_handle)?;
        if !Rc::ptr_eq(
            &self.state.internal_drag_active,
            &target.state.internal_drag_active,
        ) {
            return None;
        }
        let mut client_point = screen_point;
        if !unsafe { ScreenToClient(target_handle, &mut client_point) }.as_bool() {
            return None;
        }
        let position = logical_point(
            client_point.x as f32,
            client_point.y as f32,
            target.state.scale_factor.get(),
        );
        Some((target, target_handle, position))
    }

    pub(crate) fn release_pointer_capture(&self, reason: CaptureReleaseReason) {
        let _guard = self.state.pointer_capture.release(reason);
        if unsafe { GetCapture() } == self.get_raw_handle() {
            unsafe { ReleaseCapture() }.log_err();
        }
    }

    fn queue_pointer_cancel(&self, reason: PointerCancelReason) {
        if let Some(generation) = self.state.pointer_capture.queue_cancel(reason) {
            self.post_pointer_cancel(generation);
        }
    }

    fn post_pointer_cancel(&self, generation: usize) {
        // Capture changes may re-enter while GPUI's AppCell is borrowed. The
        // generation also prevents a queued cancellation from ending a new drag.
        unsafe {
            PostMessageW(
                Some(self.get_raw_handle()),
                WM_GPUI_POINTER_CANCELLED,
                WPARAM(self.resources.validation_number),
                LPARAM(generation as isize),
            )
        }
        .log_err();
    }

    fn handle_pointer_cancelled_msg(&self, wparam: WPARAM, lparam: LPARAM) {
        if wparam.0 != self.resources.validation_number {
            return;
        }
        let generation = lparam.0 as usize;
        if !self.state.pointer_capture.has_pending_cancel(generation) {
            return;
        }
        let Some(mut callback) = self.state.callbacks.input.take() else {
            self.post_pointer_cancel(generation);
            return;
        };
        if let Some(reason) = self.state.pointer_capture.take_cancel(generation) {
            callback(PlatformInput::PointerCancelled(PointerCancelEvent {
                reason,
            }));
        }
        self.state.callbacks.input.set(Some(callback));
    }

    fn handle_xbutton_msg(
        &self,
        handle: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
        handler: impl Fn(&Self, HWND, MouseButton, LPARAM) -> Option<isize>,
    ) -> Option<isize> {
        let nav_dir = match wparam.hiword() {
            XBUTTON1 => NavigationDirection::Back,
            XBUTTON2 => NavigationDirection::Forward,
            _ => return Some(1),
        };
        handler(self, handle, MouseButton::Navigate(nav_dir), lparam)
    }

    fn handle_mouse_wheel_msg(
        &self,
        handle: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        let modifiers = current_modifiers();

        let Some(mut func) = self.state.callbacks.input.take() else {
            return Some(1);
        };
        let scale_factor = self.state.scale_factor.get();
        let wheel_scroll_amount = match modifiers.shift {
            true => self
                .system_settings()
                .mouse_wheel_settings
                .wheel_scroll_chars
                .get(),
            false => self
                .system_settings()
                .mouse_wheel_settings
                .wheel_scroll_lines
                .get(),
        };
        let wheel_notches = wparam.signed_hiword() as f32 / WHEEL_DELTA as f32;
        let delta = wheel_scroll_delta(modifiers.shift, wheel_notches, wheel_scroll_amount);
        let mut cursor_point = POINT {
            x: lparam.signed_loword().into(),
            y: lparam.signed_hiword().into(),
        };
        unsafe { ScreenToClient(handle, &mut cursor_point).ok().log_err() };
        let input = PlatformInput::Scroll(ScrollEvent {
            position: logical_point(cursor_point.x as f32, cursor_point.y as f32, scale_factor),
            delta,
            modifiers,
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        let handled = !func(input).propagate;
        self.state.callbacks.input.set(Some(func));

        if handled { Some(0) } else { Some(1) }
    }

    fn handle_mouse_horizontal_wheel_msg(
        &self,
        handle: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        let Some(mut func) = self.state.callbacks.input.take() else {
            return Some(1);
        };
        let scale_factor = self.state.scale_factor.get();
        let wheel_scroll_chars = self
            .system_settings()
            .mouse_wheel_settings
            .wheel_scroll_chars
            .get();

        let wheel_notches = -wparam.signed_hiword() as f32 / WHEEL_DELTA as f32;
        let delta = wheel_scroll_delta(true, wheel_notches, wheel_scroll_chars);
        let mut cursor_point = POINT {
            x: lparam.signed_loword().into(),
            y: lparam.signed_hiword().into(),
        };
        unsafe { ScreenToClient(handle, &mut cursor_point).ok().log_err() };
        let event = PlatformInput::Scroll(ScrollEvent {
            position: logical_point(cursor_point.x as f32, cursor_point.y as f32, scale_factor),
            delta,
            modifiers: current_modifiers(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        let handled = !func(event).propagate;
        self.state.callbacks.input.set(Some(func));

        if handled { Some(0) } else { Some(1) }
    }

    fn retrieve_caret_position(&self) -> Option<POINT> {
        self.with_input_handler_and_scale_factor(|input_handler, scale_factor| {
            let caret_range = input_handler.selected_text_range(false)?;
            let caret_position = input_handler.bounds_for_range(caret_range.range)?;
            Some(POINT {
                // logical to physical
                x: (caret_position.origin.x.as_f32() * scale_factor) as i32,
                y: (caret_position.origin.y.as_f32() * scale_factor) as i32
                    + ((caret_position.size.height.as_f32() * scale_factor) as i32 / 2),
            })
        })
    }

    fn handle_ime_position(&self, handle: HWND) -> Option<isize> {
        if let Some(caret_position) = self.retrieve_caret_position() {
            self.update_ime_position(handle, caret_position);
        }
        Some(0)
    }

    pub(super) fn update_ime_position(&self, handle: HWND, caret_position: POINT) {
        let Some(ctx) = ImeContext::get(handle) else {
            return;
        };
        unsafe {
            ImmSetCompositionWindow(
                *ctx,
                &COMPOSITIONFORM {
                    dwStyle: CFS_POINT,
                    ptCurrentPos: caret_position,
                    ..Default::default()
                },
            )
            .ok()
            .log_err();

            ImmSetCandidateWindow(
                *ctx,
                &CANDIDATEFORM {
                    dwStyle: CFS_CANDIDATEPOS,
                    ptCurrentPos: caret_position,
                    ..Default::default()
                },
            )
            .ok()
            .log_err();
        }
    }

    fn update_ime_enabled(&self, handle: HWND) {
        let (accepts_text_input, accepts_ime_composition) = self
            .with_input_handler(|input_handler| {
                (
                    input_handler.query_accepts_text_input(),
                    input_handler.query_accepts_ime_composition(),
                )
            })
            .unwrap_or((false, false));
        let ime_enabled = accepts_text_input && accepts_ime_composition;
        if ime_enabled == self.state.ime_enabled.get() {
            return;
        }
        self.state.ime_enabled.set(ime_enabled);
        unsafe {
            if ime_enabled {
                ImmAssociateContextEx(handle, HIMC::default(), IACE_DEFAULT)
                    .ok()
                    .log_err();
            } else {
                // The IME context is per-thread, so without this check a change in this
                // window's text input state could commit an IME composition happening in another window.
                if GetFocus() == handle
                    && let Some(ctx) = ImeContext::get(handle)
                {
                    // An element that still takes text but not IME composition is a
                    // masked field. Completing there would insert the raw composition
                    // the user never got to read, so drop it instead.
                    let composition_filter = if accepts_text_input {
                        CPS_CANCEL
                    } else {
                        CPS_COMPLETE
                    };
                    ImmNotifyIME(*ctx, NI_COMPOSITIONSTR, composition_filter, 0)
                        .ok()
                        .log_err();
                }
                ImmAssociateContextEx(handle, HIMC::default(), 0)
                    .ok()
                    .log_err();
            }
        }
    }

    fn handle_ime_composition(&self, handle: HWND, lparam: LPARAM) -> Option<isize> {
        let ctx = ImeContext::get(handle)?;
        self.handle_ime_composition_inner(*ctx, lparam)
    }

    fn handle_ime_composition_inner(&self, ctx: HIMC, lparam: LPARAM) -> Option<isize> {
        dispatch_ime_composition(
            lparam.0 as u32,
            |kind| parse_ime_composition_string(ctx, kind),
            |text| {
                let cursor_pos = retrieve_composition_cursor_position(ctx);
                let position = if should_use_ime_cursor_position(ctx, cursor_pos) {
                    cursor_pos.min(text.len())
                } else {
                    text.len()
                };
                position..position
            },
            |text| {
                self.with_input_handler(|input_handler| {
                    input_handler.replace_text_in_range(None, &String::from_utf16_lossy(text));
                })
            },
            |text, selected| {
                self.with_input_handler(|input_handler| {
                    input_handler.replace_and_mark_text_in_range(
                        None,
                        &String::from_utf16_lossy(text),
                        selected,
                    );
                })
            },
        )
    }

    fn handle_calc_client_size(
        &self,
        handle: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        if !self.hide_title_bar || self.state.is_fullscreen() {
            return None;
        }

        unsafe {
            let rect = if wparam.0 == 0 {
                lparam.0 as *mut RECT
            } else {
                &raw mut (*(lparam.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0]
            };
            let saved = *rect;
            let result = DefWindowProcW(handle, WM_NCCALCSIZE, wparam, lparam);
            // Maximized windows overhang the monitor by the full frame on every side.
            let top = if self.state.is_maximized() {
                (*rect).left - saved.left
            } else {
                self.state.border_offset.top_offset.get()
            };
            (*rect).top = saved.top + top;
            Some(result.0 as isize)
        }
    }

    fn handle_activate_msg(self: &Rc<Self>, wparam: WPARAM) -> Option<isize> {
        let activated = wparam.loword() > 0;

        let this = self.clone();

        if !activated && let Some(platform) = self.resources.platform.upgrade() {
            platform.restore_cursor_visibility();
        }

        // When the window is activated (gains focus), reset the modifier tracking state.
        // This fixes the issue where Alt-Tab away and back leaves stale modifier state
        // (especially the Alt key) because Windows doesn't always send key-up events to
        // windows that have lost focus.
        if activated {
            this.state.last_reported_modifiers.set(None);
            this.state.last_reported_capslock.set(None);

            if let Some(mut func) = this.state.callbacks.input.take() {
                let input = PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                    modifiers: current_modifiers(),
                    capslock: current_capslock(),
                });
                func(input);
                this.state.callbacks.input.set(Some(func));
            }
        }

        self.resources
            .executor
            .spawn(async move {
                if !this.is_registered() {
                    return;
                }
                this.state.a11y.update_window_focus(activated);
                if this.is_registered()
                    && let Some(mut func) = this.state.callbacks.active_status_change.take()
                {
                    func(activated);
                    this.state.callbacks.active_status_change.set(Some(func));
                }
            })
            .detach();

        None
    }

    fn handle_wm_getobject(&self, wparam: WPARAM, lparam: LPARAM) -> Option<isize> {
        // When the window draws its own titlebar, Windows still keeps
        // `WS_SYSMENU` / `WS_MINIMIZEBOX` / `WS_MAXIMIZEBOX` so Snap Layouts,
        // the system menu, and window animations keep working, and collapses
        // the non-client top inset via `WM_NCCALCSIZE`. Returning `0` (or
        // falling through to `DefWindowProcW`) for `OBJID_TITLEBAR` makes UIA
        // instantiate the default non-client TitleBar proxy with offscreen
        // Minimize/Maximize/Close buttons alongside the app's own caption
        // buttons. Return `E_NOINTERFACE` so UIA omits the hidden native
        // titlebar while leaving client-area AccessKit nodes untouched.
        if let Some(result) = hidden_titlebar_getobject_result(self.hide_title_bar, lparam) {
            return Some(result);
        }
        let result = self.state.a11y.with_adapter(|a11y| {
            a11y.adapter.handle_wm_getobject(
                accesskit_windows::WPARAM(wparam.0),
                accesskit_windows::LPARAM(lparam.0),
                &mut a11y.activation_handler,
            )
        })?;
        // Release the adapter before calling `.into()`, because
        // it calls `UiaReturnRawElementProvider` which may send a nested
        // `WM_GETOBJECT` back into this window procedure.
        let lresult: accesskit_windows::LRESULT = result.into();
        Some(lresult.0)
    }

    fn handle_create_msg(&self, handle: HWND) -> Option<isize> {
        if self.hide_title_bar {
            notify_frame_changed(handle);
            Some(0)
        } else {
            None
        }
    }

    fn handle_dpi_changed_msg(
        self: &Rc<Self>,
        handle: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        self.state.window_theme.take();
        let new_dpi = wparam.loword() as f32;

        let is_maximized = self.state.is_maximized();
        let new_scale_factor = new_dpi / USER_DEFAULT_SCREEN_DPI as f32;
        self.state.scale_factor.set(new_scale_factor);
        self.state
            .border_offset
            .update(handle, new_dpi as u32, self.hide_title_bar)
            .log_err();

        self.state
            .direct_manipulation
            .set_scale_factor(new_scale_factor);

        if is_maximized {
            // SAFETY: This is the live HWND receiving WM_DPICHANGED.
            let monitor = unsafe { MonitorFromWindow(handle, MONITOR_DEFAULTTONEAREST) };
            self.state.place_maximized(monitor).log_err();
        } else if let Some(frame) = self.state.pending_dpi_change_frame.take() {
            self.state
                .place_rect(self.state.window_rect_for_frame(frame), SWP_FRAMECHANGED)
                .log_err();
        } else {
            // SAFETY: WM_DPICHANGED supplies a RECT valid for the duration of this message.
            let rect = unsafe { *(lparam.0 as *const RECT) };
            self.state
                .place_rect(rect, SET_WINDOW_POS_FLAGS::default())
                .log_err();
        }

        // `WM_SIZE` and `WM_MOVE` only arrive if the client area's device-pixel
        // size or origin changed, but both logical values change with the scale
        // either way.
        self.handle_size_change(true);
        self.reconcile_display(handle);

        Some(0)
    }

    pub(super) fn reconcile_display(self: &Rc<Self>, handle: HWND) {
        if self.destroyed.get() {
            return;
        }
        // SAFETY: `handle` is this window's live HWND on the UI thread.
        let monitor = unsafe { MonitorFromWindow(handle, MONITOR_DEFAULTTONULL) };
        if monitor.is_invalid() {
            return;
        }
        let Some(new_display) =
            WindowsDisplay::new(WindowsDisplay::display_id_for_monitor(monitor))
        else {
            return;
        };
        let current = self.state.display.get();
        if current.handle != monitor {
            self.set_display(new_display);
        } else if current.scale_factor() != new_display.scale_factor() {
            self.state.display.set(new_display);
        }
    }

    fn handle_display_change_msg(self: &Rc<Self>, handle: HWND) -> Option<isize> {
        let new_monitor = unsafe { MonitorFromWindow(handle, MONITOR_DEFAULTTONULL) };
        if new_monitor.is_invalid() {
            log::error!("No monitor detected!");
            return None;
        }
        let new_display = WindowsDisplay::new(WindowsDisplay::display_id_for_monitor(new_monitor))?;
        self.set_display(new_display);
        Some(0)
    }

    // Windows can deliver `WM_DISPLAYCHANGE` and `WM_MOVE` while GPUI is
    // updating a window (e.g. a clipboard read during a draw pumps sent
    // messages), so report the change after that update completes.
    fn set_display(self: &Rc<Self>, display: WindowsDisplay) {
        self.state.display.set(display);
        let this = self.clone();
        self.resources
            .executor
            .spawn(async move {
                if let Some(mut callback) = this.state.callbacks.display_changed.take() {
                    callback();
                    this.state.callbacks.display_changed.set(Some(callback));
                }
            })
            .detach();
    }

    fn hit_test(&self, handle: HWND, screen: POINT) -> Option<isize> {
        if self.state.is_fullscreen() {
            return None;
        }
        // Closing a window unregisters it before its queued HWND destruction runs.
        // Calling the GPUI hit-test callback after that logs "window not found".
        if !self.is_registered() {
            return None;
        }

        let callback = &self.state.callbacks.hit_test_window_control;
        let area = callback.take().and_then(|mut hit_test| {
            let area = hit_test();
            callback.set(Some(hit_test));
            area
        });
        let drag_area = match area {
            Some(WindowControlArea::Close) => Some(HTCLOSE as isize),
            Some(WindowControlArea::Max) if self.is_resizable => Some(HTMAXBUTTON as isize),
            Some(WindowControlArea::Min) if self.is_minimizable => Some(HTMINBUTTON as isize),
            Some(WindowControlArea::Drag | WindowControlArea::Max | WindowControlArea::Min)
                if self.is_movable =>
            {
                Some(HTCAPTION as isize)
            }
            Some(WindowControlArea::Max | WindowControlArea::Min) => Some(HTNOWHERE as isize),
            Some(WindowControlArea::Drag) | None => None,
        };

        if !self.hide_title_bar {
            // If the OS draws the title bar, we don't need to handle hit test messages.
            return drag_area;
        }

        if !self.is_resizable || self.state.is_maximized() {
            return drag_area;
        }

        // With a custom title bar, ask the system theme where the resize border is
        // over the top of the window, so it matches windows with a system title bar.
        let edge = self.hit_test_caption_resize(handle, screen);
        let is_button = drag_area.is_some_and(|hit| CaptionButton::from_hit(hit as u32).is_some());
        match edge {
            Some(HTTOP | HTTOPLEFT | HTTOPRIGHT) => edge.map(|hit| hit as _),
            Some(HTLEFT | HTRIGHT) if !is_button => edge.map(|hit| hit as _),
            _ => drag_area,
        }
    }

    fn handle_theme_changed_msg(&self) -> Option<isize> {
        self.state.window_theme.take();
        None
    }

    fn hit_test_caption_resize(&self, handle: HWND, screen: POINT) -> Option<u32> {
        let mut window = RECT::default();
        unsafe { GetWindowRect(handle, &mut window) }.log_err()?;
        let width = window.right - window.left;
        let point = POINT {
            x: screen.x - window.left,
            y: screen.y - window.top,
        };
        let mut theme = self.state.window_theme.borrow_mut();
        let theme = theme.get_or_insert_with(|| unsafe {
            Owned::new(OpenThemeDataForDpi(
                Some(handle),
                w!("WINDOW"),
                GetDpiForWindow(handle),
            ))
        });
        if !theme.is_invalid() {
            let caption = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: self.state.border_offset.caption_height(),
            };
            let hit = unsafe {
                HitTestThemeBackground(
                    **theme,
                    None,
                    WP_CAPTIONSIZINGTEMPLATE.0,
                    FS_ACTIVE.0,
                    HIT_TEST_BACKGROUND_OPTIONS(
                        HTTB_SIZINGTEMPLATE.0
                            | HTTB_RESIZINGBORDER_LEFT.0
                            | HTTB_RESIZINGBORDER_TOP.0
                            | HTTB_RESIZINGBORDER_RIGHT.0,
                    ),
                    &caption,
                    None,
                    point,
                )
            };
            if let Ok(hit) = hit {
                return Some(hit.into());
            }
        }
        // Without a theme, the top edge is as thick as the side frames, and
        // its corners are where it meets them.
        let (frame, _, _, _) = self.state.border_offset.sides();
        if !(0..frame).contains(&point.y) {
            return None;
        }
        Some(if point.x < frame {
            HTTOPLEFT
        } else if point.x >= width - frame {
            HTTOPRIGHT
        } else {
            HTTOP
        })
    }

    fn handle_nc_mouse_move_msg(&self, handle: HWND, lparam: LPARAM) -> Option<isize> {
        self.start_tracking_mouse(handle, TME_LEAVE | TME_NONCLIENT);
        self.restore_cursor_after_hide();

        let mut func = self.state.callbacks.input.take()?;
        let scale_factor = self.state.scale_factor.get();

        let mut cursor_point = POINT {
            x: lparam.signed_loword().into(),
            y: lparam.signed_hiword().into(),
        };
        unsafe { ScreenToClient(handle, &mut cursor_point).ok().log_err() };
        let input = PlatformInput::MouseMove(MouseMoveEvent {
            position: logical_point(cursor_point.x as f32, cursor_point.y as f32, scale_factor),
            pressed_button: None,
            modifiers: current_modifiers(),
        });
        let handled = !func(input).propagate;
        self.state.callbacks.input.set(Some(func));

        if handled { Some(0) } else { None }
    }

    /// Runs the action for a caption button whose press was released on it.
    fn finish_caption_button_press(&self, handle: HWND, pressed: CaptionButton) {
        // A listener can close the window during the `MouseUp` dispatch, and
        // posting the action to a destroyed window would go nowhere.
        if self.destroyed.get() {
            return;
        }

        match pressed {
            CaptionButton::Minimize if self.is_minimizable => {
                // SAFETY: The receiving window is still live and the command takes no pointers.
                unsafe { ShowWindowAsync(handle, SW_MINIMIZE).ok().log_err() };
            }
            CaptionButton::Maximize if self.is_resizable => {
                self.toggle_maximize();
            }
            CaptionButton::Close => {
                // SAFETY: WM_CLOSE carries no borrowed data to the receiving window.
                unsafe {
                    PostMessageW(Some(handle), WM_CLOSE, WPARAM::default(), LPARAM::default())
                        .log_err()
                };
            }
            CaptionButton::Minimize | CaptionButton::Maximize => {}
        }
    }

    /// Cancels a press when capture is transferred or released without a mouse-up.
    fn handle_capture_changed_msg(self: &Rc<Self>, handle: HWND, lparam: LPARAM) -> Option<isize> {
        // `WM_CAPTURECHANGED` reports the window gaining the capture in
        // `lParam`; `wParam` is unused.
        let new_capture = HWND(lparam.0 as _);
        if new_capture == handle || !self.state.caption_button_press.take().is_held() {
            return None;
        }

        // This runs in the window procedure, so the update waits for the
        // executor. A listener may still own the input callback at this point.
        let window = Rc::downgrade(self);
        let cancel = self.resources.executor.spawn(async move {
            let Some(window) = window.upgrade() else {
                return;
            };
            // An off-window release can still click a captured hitbox (gpui#615).
            window.dispatch_mouse_up(
                MouseButton::Left,
                point(px(-1.), px(-1.)),
                window.state.click_state.current_count.get(),
            );
            window.handle_mouse_leave_msg(handle);
        });
        self.state.pending_caption_cancel.set(Some(cancel));
        None
    }

    fn handle_nc_mouse_down_msg(
        &self,
        handle: HWND,
        button: MouseButton,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        self.state.pending_caption_cancel.set(None);
        // A press on a sizing border is not a client press: `DefWindowProc`
        // starts the interactive resize loop, takes the capture and consumes the
        // release. Forwarding it to GPUI would arm a click or a drag candidate
        // that no mouse-up can ever clear, so only caption buttons -- which the
        // app may draw itself and take over -- are handed to the client.
        if is_resize_border_hit(wparam.0 as u32) {
            return None;
        }
        // Only app-drawn caption buttons are ours to end. With the OS title bar
        // `DefWindowProc` owns the press, its capture and the action.
        let captured = if button == MouseButton::Left
            && self.hide_title_bar
            && let Some(control) = CaptionButton::from_hit(wparam.0 as u32)
        {
            // `DefWindowProc` captures the mouse for the caption press we take
            // from it. Without the capture, the moves and the release go to
            // whatever window is under the pointer once it leaves this one.
            // SAFETY: The receiving HWND belongs to this UI thread.
            unsafe { SetCapture(handle) };
            // Another window owns the mouse, so leave the press to
            // `DefWindowProc` instead of holding one that no release can end.
            // SAFETY: GetCapture queries this UI thread's capture.
            if unsafe { GetCapture() } == handle {
                self.state
                    .caption_button_press
                    .set(CaptionButtonPress::Held(control));
                true
            } else {
                false
            }
        } else {
            false
        };

        if let Some(mut func) = self.state.callbacks.input.take() {
            let scale_factor = self.state.scale_factor.get();
            let mut cursor_point = POINT {
                x: lparam.signed_loword().into(),
                y: lparam.signed_hiword().into(),
            };
            // SAFETY: The receiving HWND is live and cursor_point is writable.
            unsafe { ScreenToClient(handle, &mut cursor_point).ok().log_err() };
            let physical_point = point(DevicePixels(cursor_point.x), DevicePixels(cursor_point.y));
            let click_count = self.state.click_state.update(button, physical_point);

            let input = PlatformInput::MouseDown(MouseDownEvent {
                button,
                position: logical_point(cursor_point.x as f32, cursor_point.y as f32, scale_factor),
                modifiers: current_modifiers(),
                click_count,
                first_mouse: false,
            });
            let handled = !func(input).propagate;
            self.state.callbacks.input.set(Some(func));

            if handled {
                // The app took the press, so only the capture stays ours: it
                // still returns the release to this window, but the platform
                // does not act on it.
                if captured && self.state.caption_button_press.get().is_held() {
                    self.state
                        .caption_button_press
                        .set(CaptionButtonPress::AppHandled);
                }
                return Some(0);
            }
        }

        captured.then_some(0)
    }

    fn handle_nc_mouse_up_msg(
        &self,
        handle: HWND,
        button: MouseButton,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        let mut position = POINT {
            x: lparam.signed_loword().into(),
            y: lparam.signed_hiword().into(),
        };
        // SAFETY: The receiving HWND is live and position is writable.
        unsafe { ScreenToClient(handle, &mut position).ok().log_err() };
        if button == MouseButton::Right && self.hide_title_bar && wparam.0 == HTCAPTION as usize {
            let position = logical_point(
                position.x as f32,
                position.y as f32,
                self.state.scale_factor.get(),
            );
            if self
                .dispatch_mouse_up(button, position, 1)
                .is_none_or(|result| result.propagate && !result.default_prevented)
            {
                self.request_window_menu(lparam);
            }
            return Some(0);
        }
        self.mouse_up(handle, button, position, Some(wparam.0 as u32))
    }

    fn handle_set_cursor(&self, handle: HWND, wparam: WPARAM, lparam: LPARAM) -> Option<isize> {
        if self.state.pointer_lock.borrow().active() {
            unsafe { SetCursor(None) };
            return Some(1);
        }
        let target = HWND(wparam.0 as _);
        if crate::native_cursor::native_child_owns_cursor(handle, target) {
            // DefWindowProc asks the parent before applying a child's cursor.
            // Returning FALSE without SetCursor keeps the native input path intact.
            log::trace!(target: "gpui::native_cursor", "native WM_SETCURSOR owner={} source={} hit={}", handle.0 as usize, target.0 as usize, lparam.loword());
            return Some(0);
        }
        let resizing = matches!(
            lparam.loword() as u32,
            HTLEFT
                | HTRIGHT
                | HTTOP
                | HTTOPLEFT
                | HTTOPRIGHT
                | HTBOTTOM
                | HTBOTTOMLEFT
                | HTBOTTOMRIGHT
        );
        self.state.resizing_cursor.set(resizing);
        self.apply_cursor(self.resources.platform.upgrade()?.cursor_handle())
            .then_some(1)
    }

    fn handle_system_settings_changed(
        &self,
        handle: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        if wparam.0 != 0 {
            self.state.click_state.system_update(wparam.0);
            self.state
                .border_offset
                .update(
                    handle,
                    unsafe { GetDpiForWindow(handle) },
                    self.hide_title_bar,
                )
                .log_err();
            // system settings may emit a window message which wants to take the refcell self.state, so drop it

            self.system_settings().update(wparam.0);
        } else {
            self.handle_system_theme_changed(lparam)?;
        };

        Some(0)
    }

    fn handle_system_theme_changed(&self, lparam: LPARAM) -> Option<isize> {
        // lParam is a pointer to a string that indicates the area containing the system parameter
        // that was changed.
        let parameter = PCWSTR::from_raw(lparam.0 as _);
        if unsafe { !parameter.is_null() && !parameter.is_empty() }
            && let Some(parameter_string) = unsafe { parameter.to_string() }.log_err()
        {
            log::info!("System settings changed: {}", parameter_string);
            if parameter_string.as_str() == "ImmersiveColorSet" {
                self.apply_appearance(self.resources.platform.upgrade()?.window_appearance());
            }
        }
        Some(0)
    }

    fn handle_input_language_changed(&self) -> Option<isize> {
        // Clear both our marker and Win32's thread-local dead-key state when switching layouts.
        flush_pending_dead_key();
        unsafe {
            PostMessageW(
                Some(self.resources.platform_window_handle),
                WM_GPUI_KEYBOARD_LAYOUT_CHANGED,
                WPARAM(self.resources.validation_number),
                LPARAM(0),
            )
            .log_err();
        }
        Some(0)
    }

    fn handle_window_visibility_changed(
        self: &Rc<Self>,
        handle: HWND,
        wparam: WPARAM,
    ) -> Option<isize> {
        self.report_visibility();
        if wparam.0 == 1 {
            self.draw_window(handle, false);
        }
        None
    }

    /// The vsync thread saw the window become presentable or stop being so.
    /// Cloaking, e.g. switching virtual desktops, sends the window no message
    /// of its own.
    fn handle_presentability_changed(self: &Rc<Self>, wparam: WPARAM) -> Option<isize> {
        if wparam.0 != self.resources.validation_number {
            return None;
        }
        self.report_visibility();
        Some(0)
    }

    // The window procedure can run while GPUI is updating this window (e.g.
    // `ShowWindow` from an action handler), so deliver observers after that
    // update completes, as activation does. The state is read at delivery so
    // a burst of messages collapses to the final value.
    fn report_visibility(self: &Rc<Self>) {
        if self.state.last_visibility.get().is_none() {
            return;
        }
        let this = self.clone();
        self.resources
            .executor
            .spawn(async move {
                let visibility = this.visibility();
                if this.state.last_visibility.get() == Some(visibility) {
                    return;
                }
                this.state.last_visibility.set(Some(visibility));
                if let Some(mut callback) = this.state.callbacks.visibility_change.take() {
                    callback(visibility);
                    this.state.callbacks.visibility_change.set(Some(callback));
                }
            })
            .detach();
    }

    fn handle_gpui_events(
        self: &Rc<Self>,
        handle: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        if wparam.0 != self.resources.validation_number {
            return None;
        }
        match message {
            WM_GPUI_FORCE_UPDATE_WINDOW => self.draw_window(handle, true),
            #[cfg(feature = "d3d11")]
            WM_GPUI_GPU_DEVICE_LOST => self.handle_device_lost(lparam),
            WM_GPUI_START_WINDOW_DRAG => {
                self.start_window_drag(handle, lparam.0 as u32);
                Some(0)
            }
            WM_GPUI_SHOW_WINDOW_MENU => {
                self.show_system_menu(handle, lparam);
                Some(0)
            }
            _ => unreachable!(),
        }
    }

    fn start_window_drag(&self, handle: HWND, hit: u32) {
        if self.state.is_fullscreen() || !is_window_presentable(handle) {
            return;
        }
        // SAFETY: The HWND belongs to the receiving UI thread. Give the
        // native frame the press without redispatching it through GPUI.
        unsafe {
            if GetKeyState(VK_LBUTTON.0.into()) >= 0 {
                return;
            }
            let position = LPARAM(GetMessagePos() as isize);
            if GetCapture() == handle {
                ReleaseCapture().log_err();
            }
            if !self.destroyed.get() {
                DefWindowProcW(handle, WM_NCLBUTTONDOWN, WPARAM(hit as usize), position);
            }
        }
    }

    fn show_system_menu(&self, handle: HWND, screen_position: LPARAM) {
        if self.state.is_fullscreen() || !is_window_presentable(handle) {
            return;
        }
        let maximized = self.state.is_maximized();
        // SAFETY: The menu belongs to this window and no pointers cross the message loop.
        unsafe {
            let menu = GetSystemMenu(handle, false);
            if menu.is_invalid() {
                return;
            }
            // Unlike Alt+Space, TrackPopupMenu doesn't update the system commands.
            for (command, enabled) in [
                (SC_RESTORE, maximized),
                (SC_MOVE, self.is_movable && !maximized),
                (SC_SIZE, self.is_resizable && !maximized),
                (SC_MINIMIZE, self.is_minimizable),
                (SC_MAXIMIZE, self.is_resizable && !maximized),
            ] {
                let state = if enabled {
                    MF_ENABLED
                } else {
                    MF_GRAYED | MF_DISABLED
                };
                let _ = EnableMenuItem(menu, command, MF_BYCOMMAND | state);
            }
            SetMenuDefaultItem(menu, SC_CLOSE, 0).log_err();
            let command = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                screen_position.signed_loword().into(),
                screen_position.signed_hiword().into(),
                None,
                handle,
                None,
            );
            if command.0 != 0 && !self.destroyed.get() {
                PostMessageW(
                    Some(handle),
                    WM_SYSCOMMAND,
                    WPARAM(command.0 as usize),
                    LPARAM(0),
                )
                .log_err();
            }
        }
    }

    #[cfg(feature = "d3d11")]
    fn handle_device_lost(&self, lparam: LPARAM) -> Option<isize> {
        if lparam.0 == 0 {
            return None;
        }
        let graphics = lparam.0 as *const GraphicsSession;
        // The sender keeps the graphics handle alive for the synchronous message.
        let graphics = unsafe { &*graphics };
        let Some(result) = self.state.renderer.borrow_mut().recover(graphics) else {
            return Some(0);
        };
        if let Err(err) = result {
            panic!("Device lost: {err}");
        }
        // Make sure the first `draw_window` after recovery (whether it comes
        // from the forced WM_GPUI_FORCE_UPDATE_WINDOW or a stray WM_PAINT in
        // between) is treated as a forced render so it both clears
        // `skip_draws` and bypasses the view cache.
        self.state.force_render_pending.set(true);
        Some(0)
    }

    fn handle_dm_pointer_hit_test(&self, wparam: WPARAM) -> Option<isize> {
        self.state.direct_manipulation.on_pointer_hit_test(wparam);
        None
    }

    #[inline]
    fn draw_window(&self, handle: HWND, force_render: bool) -> Option<isize> {
        let Some(_guard) = self.resources.draw_coordinator.try_begin_draw() else {
            log::debug!("deferring re-entrant draw of window {handle:?}");
            if force_render {
                self.state.force_render_pending.set(true);
            }
            // Validate the region so a nested message pump doesn't keep
            // re-dispatching WM_PAINT for the still-invalid region in a busy
            // loop until the in-progress draw unwinds. The vsync worker
            // invalidates the window again for the requested frame, so the
            // deferred frame still gets drawn, at most one vsync late. A window
            // that stops being presentable keeps the request until it is shown.
            unsafe { ValidateRect(Some(handle), None).ok().log_err() };
            self.request_vsync_frame();
            return Some(0);
        };
        let mut request_frame = self.state.callbacks.request_frame.take()?;
        // Validate before the frame. If the vsync worker invalidates the window
        // during the frame, for a frame requested meanwhile, that invalidation
        // must survive to deliver another WM_PAINT.
        // SAFETY: `handle` is this live window, which is handling a message.
        unsafe { ValidateRect(Some(handle), None).ok().log_err() };

        self.state.direct_manipulation.update();

        let events = self.state.direct_manipulation.drain_events();
        if !events.is_empty() {
            if let Some(mut func) = self.state.callbacks.input.take() {
                for event in events {
                    func(event);
                }
                self.state.callbacks.input.set(Some(func));
            }
        }
        // Direct Manipulation advances a touchpad gesture only when `update`
        // runs, so keep requesting frames while a gesture or its inertia runs.
        if self.state.direct_manipulation.needs_updates() {
            self.request_vsync_frame();
        }

        let force_render = force_render || self.state.force_render_pending.take();
        if force_render {
            // Re-enable drawing after a device loss recovery. The forced render
            // will rebuild the scene with fresh atlas textures.
            self.state.renderer.borrow_mut().mark_drawable();
        }
        let (signal_at, signal_source) = self.state.frame_signal.take().map_or(
            (None, FrameRequestSource::NativeCallback),
            |(at, source)| (Some(at), source),
        );
        request_frame(RequestFrameOptions {
            bypass_inactive_throttling: false,
            require_presentation: false,
            force_render,
            signal_at,
            signal_source,
        });

        self.state.callbacks.request_frame.set(Some(request_frame));
        self.update_ime_enabled(handle);

        Some(0)
    }

    #[inline]
    fn parse_char_message(&self, wparam: WPARAM) -> Option<String> {
        let code_point = wparam.loword();

        // https://www.unicode.org/versions/Unicode16.0.0/core-spec/chapter-3/#G2630
        match code_point {
            0xD800..=0xDBFF => {
                // High surrogate, wait for low surrogate
                self.state.pending_surrogate.set(Some(code_point));
                None
            }
            0xDC00..=0xDFFF => {
                if let Some(high_surrogate) = self.state.pending_surrogate.take() {
                    // Low surrogate, combine with pending high surrogate
                    String::from_utf16(&[high_surrogate, code_point]).ok()
                } else {
                    // Invalid low surrogate without a preceding high surrogate
                    log::warn!(
                        "Received low surrogate without a preceding high surrogate: {code_point:x}"
                    );
                    None
                }
            }
            _ => {
                self.state.pending_surrogate.set(None);
                char::from_u32(code_point as u32)
                    .filter(|c| !c.is_control())
                    .map(|c| c.to_string())
            }
        }
    }

    /// Clear the hidden flag and restore the cursor immediately
    fn restore_cursor_after_hide(&self) {
        if let Some(platform) = self.resources.platform.upgrade()
            && platform.restore_cursor_visibility()
        {
            self.apply_cursor(platform.cursor_handle());
        }
    }

    fn start_tracking_mouse(&self, handle: HWND, flags: TRACKMOUSEEVENT_FLAGS) {
        if !self.state.mouse_tracking.replace(true) {
            unsafe {
                TrackMouseEvent(&mut TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: flags,
                    hwndTrack: handle,
                    dwHoverTime: HOVER_DEFAULT,
                })
                .log_err()
            };
        }
        if !self.state.hovered.replace(true) {
            if let Some(mut callback) = self.state.callbacks.hovered_status_change.take() {
                callback(true);
                self.state
                    .callbacks
                    .hovered_status_change
                    .set(Some(callback));
            }
        }
    }

    fn with_input_handler<F, R>(&self, f: F) -> Option<R>
    where
        F: FnOnce(&mut PlatformInputHandler) -> R,
    {
        let mut input_handler = self.state.input_handler.take()?;
        let result = f(&mut input_handler);
        self.state.input_handler.set(Some(input_handler));
        Some(result)
    }

    fn with_input_handler_and_scale_factor<F, R>(&self, f: F) -> Option<R>
    where
        F: FnOnce(&mut PlatformInputHandler, f32) -> Option<R>,
    {
        let mut input_handler = self.state.input_handler.take()?;
        let scale_factor = self.state.scale_factor.get();

        let result = f(&mut input_handler, scale_factor);
        self.state.input_handler.set(Some(input_handler));
        result
    }
}

struct ImeContext {
    hwnd: HWND,
    himc: HIMC,
}

impl ImeContext {
    fn get(hwnd: HWND) -> Option<Self> {
        let himc = unsafe { ImmGetContext(hwnd) };
        if himc.is_invalid() {
            return None;
        }
        Some(Self { hwnd, himc })
    }
}

impl std::ops::Deref for ImeContext {
    type Target = HIMC;
    fn deref(&self) -> &HIMC {
        &self.himc
    }
}

impl Drop for ImeContext {
    fn drop(&mut self) {
        unsafe {
            ImmReleaseContext(self.hwnd, self.himc).ok().log_err();
        }
    }
}

fn handle_key_event<F>(
    wparam: WPARAM,
    lparam: LPARAM,
    state: &WindowsWindowState,
    is_key_down: bool,
    f: F,
) -> Option<PlatformInput>
where
    F: FnOnce(Keystroke, bool) -> PlatformInput,
{
    let virtual_key = VIRTUAL_KEY(wparam.loword());
    let modifiers = current_modifiers();

    match virtual_key {
        VK_SHIFT | VK_CONTROL | VK_MENU | VK_LMENU | VK_RMENU | VK_LWIN | VK_RWIN => {
            if state
                .last_reported_modifiers
                .get()
                .is_some_and(|prev_modifiers| prev_modifiers == modifiers)
            {
                return None;
            }
            state.last_reported_modifiers.set(Some(modifiers));
            Some(PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                modifiers,
                capslock: current_capslock(),
            }))
        }
        VK_PACKET => None,
        VK_CAPITAL => {
            let capslock = current_capslock();
            if state
                .last_reported_capslock
                .get()
                .is_some_and(|prev_capslock| prev_capslock == capslock)
            {
                return None;
            }
            state.last_reported_capslock.set(Some(capslock));
            Some(PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                modifiers,
                capslock,
            }))
        }
        vkey => {
            let keystroke = parse_normal_key(vkey, lparam, modifiers, is_key_down)?;
            Some(f(keystroke.0, keystroke.1))
        }
    }
}

fn dispatch_ime_composition(
    flags: u32,
    mut read_text: impl FnMut(IME_COMPOSITION_STRING) -> Option<Vec<u16>>,
    mut caret: impl FnMut(&[u16]) -> std::ops::Range<usize>,
    mut commit: impl FnMut(&[u16]) -> Option<()>,
    mut mark: impl FnMut(&[u16], Option<std::ops::Range<usize>>) -> Option<()>,
) -> Option<isize> {
    if flags == 0 {
        // Japanese IMEs can cancel composition with a zero flag message.
        commit(&[])?;
        return Some(0);
    }
    if flags & GCS_RESULTSTR.0 > 0 {
        commit(&read_text(GCS_RESULTSTR)?)?;
    }
    if flags & (GCS_COMPSTR.0 | GCS_CURSORPOS.0) > 0 {
        let text = read_text(GCS_COMPSTR)?;
        let selected = (!text.is_empty() && flags & GCS_CURSORPOS.0 > 0).then(|| caret(&text));
        mark(&text, selected)?;
    }
    (flags & (GCS_RESULTSTR.0 | GCS_COMPSTR.0 | GCS_CURSORPOS.0) > 0).then_some(0)
}

fn parse_ime_composition_string(ctx: HIMC, comp_type: IME_COMPOSITION_STRING) -> Option<Vec<u16>> {
    let bytes = read_ime_composition(ctx, comp_type)?;
    Some(utf16_from_bytes(&bytes))
}

fn read_ime_composition(ctx: HIMC, comp_type: IME_COMPOSITION_STRING) -> Option<Vec<u8>> {
    read_sized(|buffer| {
        let (ptr, len) = match buffer {
            Some(buffer) => (Some(buffer.as_mut_ptr().cast()), buffer.len() as u32),
            None => (None, 0),
        };
        // SAFETY: `ptr` is either null with a length of 0, or points to `len` writable bytes
        // that outlive the call.
        unsafe { ImmGetCompositionStringW(ctx, comp_type, ptr, len) }
    })
}

/// Asks `read` for a size in bytes, then calls it again with a buffer of that size.
///
/// `read` returns what `ImmGetCompositionStringW` does: a number of bytes, or a negative
/// `IMM_ERROR_*` code, for which this returns `None`.
fn read_sized(mut read: impl FnMut(Option<&mut [u8]>) -> i32) -> Option<Vec<u8>> {
    let size = usize::try_from(read(None)).ok()?;
    let mut bytes = vec![0; size];
    if size > 0 {
        let written = usize::try_from(read(Some(&mut bytes))).ok()?;
        bytes.truncate(written);
    }
    Some(bytes)
}

fn utf16_from_bytes(bytes: &[u8]) -> Vec<u16> {
    let (units, _) = bytes.as_chunks();
    units.iter().copied().map(u16::from_ne_bytes).collect()
}

#[inline]
fn retrieve_composition_cursor_position(ctx: HIMC) -> usize {
    unsafe { ImmGetCompositionStringW(ctx, GCS_CURSORPOS, None, 0) as usize }
}

fn should_use_ime_cursor_position(ctx: HIMC, cursor_pos: usize) -> bool {
    let Some(attrs) = read_ime_composition(ctx, GCS_COMPATTR) else {
        return false;
    };

    // Keep the cursor adjacent to the inserted text by only using the suggested position
    // if it's adjacent to unconverted text.
    let at_cursor_is_input = cursor_pos < attrs.len() && attrs[cursor_pos] == (ATTR_INPUT as u8);
    let before_cursor_is_input = cursor_pos > 0
        && (cursor_pos - 1) < attrs.len()
        && attrs[cursor_pos - 1] == (ATTR_INPUT as u8);

    at_cursor_is_input || before_cursor_is_input
}

fn hidden_titlebar_getobject_result(hide_title_bar: bool, lparam: LPARAM) -> Option<isize> {
    if hide_title_bar && (lparam.0 as i32) == OBJID_TITLEBAR.0 {
        Some(E_NOINTERFACE.0 as isize)
    } else {
        None
    }
}

pub(super) fn notify_frame_changed(handle: HWND) {
    unsafe {
        SetWindowPos(
            handle,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED
                | SWP_NOACTIVATE
                | SWP_NOCOPYBITS
                | SWP_NOMOVE
                | SWP_NOOWNERZORDER
                | SWP_NOREPOSITION
                | SWP_NOSENDCHANGING
                | SWP_NOSIZE
                | SWP_NOZORDER,
        )
        .log_err();
    }
}

#[cfg(test)]
mod tests {
    use super::{hidden_titlebar_getobject_result, read_sized, utf16_from_bytes};
    use windows::Win32::{
        Foundation::{E_NOINTERFACE, LPARAM},
        UI::{
            Input::Ime::{IMM_ERROR_GENERAL, IMM_ERROR_NODATA},
            WindowsAndMessaging::{OBJID_CLIENT, OBJID_TITLEBAR},
        },
    };

    #[test]
    fn test_hidden_titlebar_suppresses_native_titlebar_getobject() {
        let sign_extended = LPARAM(OBJID_TITLEBAR.0 as isize);
        assert_eq!(
            hidden_titlebar_getobject_result(true, sign_extended),
            Some(E_NOINTERFACE.0 as isize)
        );
        assert!(hidden_titlebar_getobject_result(true, sign_extended).unwrap() < 0);

        // Some callers zero-extend the 32-bit object ID into LPARAM on 64-bit Windows.
        let zero_extended = LPARAM(OBJID_TITLEBAR.0 as u32 as isize);
        assert_eq!(
            hidden_titlebar_getobject_result(true, zero_extended),
            Some(E_NOINTERFACE.0 as isize)
        );

        // Native titlebar windows keep the system TitleBar UIA proxy.
        assert_eq!(hidden_titlebar_getobject_result(false, sign_extended), None);

        // Client-area AccessKit queries pass through untouched.
        let client_objid = LPARAM(OBJID_CLIENT.0 as isize);
        let uia_root_objid = LPARAM(-25);
        assert_eq!(hidden_titlebar_getobject_result(true, client_objid), None);
        assert_eq!(hidden_titlebar_getobject_result(true, uia_root_objid), None);
    }

    #[test]
    fn test_ime_composition_errors_are_not_sizes() {
        for error in [IMM_ERROR_NODATA, IMM_ERROR_GENERAL] {
            assert_eq!(read_sized(|_| error), None);
            assert_eq!(
                read_sized(|buffer| if buffer.is_some() { error } else { 4 }),
                None
            );
        }

        // An empty composition is still reported, so that it clears the marked text.
        assert_eq!(read_sized(|_| 0), Some(Vec::new()));
    }

    #[test]
    fn test_ime_composition_keeps_only_the_bytes_written() {
        let read = read_sized(|buffer| {
            let Some(buffer) = buffer else {
                return 6;
            };
            buffer[..2].copy_from_slice(&[1, 2]);
            2
        });
        assert_eq!(read, Some(vec![1, 2]));
    }

    #[test]
    fn test_ime_composition_text_decodes_from_unaligned_bytes() {
        let mut bytes = vec![0xff];
        bytes.extend("にほ".encode_utf16().flat_map(u16::to_ne_bytes));
        let text = utf16_from_bytes(&bytes[1..]);
        assert_eq!(String::from_utf16(&text).unwrap(), "にほ");
    }
}

#[cfg(test)]
mod pointer_capture_tests {
    use super::{CaptureReleaseReason, PointerCaptureState};
    use gpui::PointerCancelReason;
    use std::{cell::Cell, rc::Rc};

    #[test]
    fn pointer_cancel_from_another_window_cannot_end_the_new_capture() {
        let generation = Rc::new(Cell::new(0));
        let source = PointerCaptureState::new(generation.clone());
        let target = PointerCaptureState::new(generation);
        source.begin();
        let old = source
            .queue_cancel(PointerCancelReason::CaptureLost)
            .expect("source capture");
        target.begin();
        assert!(source.take_cancel(old).is_none());
        assert!(
            source
                .queue_cancel(PointerCancelReason::CaptureLost)
                .is_none()
        );
        let new = target
            .queue_cancel(PointerCancelReason::CancelMode)
            .expect("target capture");
        assert_eq!(
            target.take_cancel(new),
            Some(PointerCancelReason::CancelMode)
        );
    }

    #[test]
    fn pointer_cancel_capture_loss_is_delivered_once() {
        let capture = PointerCaptureState::default();
        capture.begin();
        let generation = capture
            .queue_cancel(PointerCancelReason::CaptureLost)
            .expect("active capture");
        assert!(
            capture
                .queue_cancel(PointerCancelReason::CancelMode)
                .is_none()
        );
        assert_eq!(
            capture.take_cancel(generation),
            Some(PointerCancelReason::CaptureLost)
        );
        assert!(capture.take_cancel(generation).is_none());
    }

    #[test]
    fn pointer_cancel_pending_loss_rejects_a_late_mouse_up() {
        let capture = PointerCaptureState::default();
        capture.begin();
        let generation = capture
            .queue_cancel(PointerCancelReason::CaptureLost)
            .expect("lost capture");
        assert!(capture.has_pending_cancel(capture.own_generation.get()));
        // Match the late-up path: release capture without completing the
        // gesture, then let the posted message clear GPUI's pointer state.
        {
            let _guard = capture.release(CaptureReleaseReason::Cancelled);
            assert!(capture.has_pending_cancel(generation));
        }
        assert_eq!(
            capture.take_cancel(generation),
            Some(PointerCancelReason::CaptureLost)
        );
        assert!(!capture.has_pending_cancel(generation));
        assert!(capture.take_cancel(generation).is_none());
    }

    #[test]
    fn pointer_cancel_normal_release_and_native_handoff_do_not_cancel() {
        for reason in [
            CaptureReleaseReason::MouseUp,
            CaptureReleaseReason::NativeDrag,
        ] {
            let capture = PointerCaptureState::default();
            capture.begin();
            let generation = capture
                .queue_cancel(PointerCancelReason::CaptureLost)
                .expect("active capture");
            {
                let _guard = capture.release(reason);
                assert!(
                    capture
                        .queue_cancel(PointerCancelReason::CaptureLost)
                        .is_none()
                );
            }
            assert!(capture.take_cancel(generation).is_none());
            assert!(
                capture
                    .queue_cancel(PointerCancelReason::CancelMode)
                    .is_none()
            );
        }
    }

    #[test]
    fn pointer_cancel_old_message_cannot_cancel_a_new_gesture() {
        let capture = PointerCaptureState::default();
        capture.begin();
        let old = capture
            .queue_cancel(PointerCancelReason::CaptureLost)
            .expect("first capture");
        capture.begin();
        let new = capture
            .queue_cancel(PointerCancelReason::CancelMode)
            .expect("second capture");
        assert!(capture.take_cancel(old).is_none());
        assert_eq!(
            capture.take_cancel(new),
            Some(PointerCancelReason::CancelMode)
        );
    }

    #[test]
    fn pointer_cancel_explicit_cancel_mode_preserves_queued_notification() {
        let capture = PointerCaptureState::default();
        capture.begin();
        let generation = capture
            .queue_cancel(PointerCancelReason::CancelMode)
            .expect("active capture");
        {
            let _guard = capture.release(CaptureReleaseReason::Cancelled);
            assert!(
                capture
                    .queue_cancel(PointerCancelReason::CaptureLost)
                    .is_none()
            );
        }
        assert_eq!(
            capture.take_cancel(generation),
            Some(PointerCancelReason::CancelMode)
        );
        capture.begin();
        assert!(
            capture
                .queue_cancel(PointerCancelReason::CaptureLost)
                .is_some()
        );
    }
}

#[cfg(test)]
mod ime_composition_tests {
    use super::dispatch_ime_composition;
    use std::{cell::RefCell, ops::Range};
    use windows::Win32::UI::Input::Ime::{GCS_COMPSTR, GCS_CURSORPOS, GCS_RESULTSTR};

    #[derive(Debug, PartialEq)]
    enum Update {
        Commit(String),
        Mark(String, Option<Range<usize>>),
    }

    fn dispatch(flags: u32) -> (Option<isize>, Vec<Update>, Vec<u32>) {
        let updates = RefCell::new(Vec::new());
        let mut reads = Vec::new();
        let result = dispatch_ime_composition(
            flags,
            |kind| {
                reads.push(kind.0);
                Some(
                    if kind == GCS_RESULTSTR {
                        "中"
                    } else {
                        "zhong"
                    }
                    .encode_utf16()
                    .collect(),
                )
            },
            |_| 2..2,
            |text| {
                updates
                    .borrow_mut()
                    .push(Update::Commit(String::from_utf16_lossy(text)));
                Some(())
            },
            |text, selected| {
                updates
                    .borrow_mut()
                    .push(Update::Mark(String::from_utf16_lossy(text), selected));
                Some(())
            },
        );
        (result, updates.into_inner(), reads)
    }

    #[test]
    fn cursor_only_notification_updates_current_composition_without_committing() {
        let (result, updates, reads) = dispatch(GCS_CURSORPOS.0);
        assert_eq!(result, Some(0));
        assert_eq!(reads, [GCS_COMPSTR.0]);
        assert_eq!(updates, [Update::Mark("zhong".into(), Some(2..2))]);
    }

    #[test]
    fn text_and_cursor_notification_marks_once_and_text_only_keeps_default_selection() {
        let (_, updates, reads) = dispatch(GCS_COMPSTR.0 | GCS_CURSORPOS.0);
        assert_eq!(reads, [GCS_COMPSTR.0]);
        assert_eq!(updates, [Update::Mark("zhong".into(), Some(2..2))]);
        let (_, updates, _) = dispatch(GCS_COMPSTR.0);
        assert_eq!(updates, [Update::Mark("zhong".into(), None)]);
    }

    #[test]
    fn result_and_cancel_preserve_commit_order_and_do_not_duplicate_text() {
        let (_, updates, reads) = dispatch(GCS_RESULTSTR.0);
        assert_eq!(reads, [GCS_RESULTSTR.0]);
        assert_eq!(updates, [Update::Commit("中".into())]);
        let (_, updates, reads) = dispatch(GCS_RESULTSTR.0 | GCS_COMPSTR.0 | GCS_CURSORPOS.0);
        assert_eq!(reads, [GCS_RESULTSTR.0, GCS_COMPSTR.0]);
        assert_eq!(
            updates,
            [
                Update::Commit("中".into()),
                Update::Mark("zhong".into(), Some(2..2))
            ]
        );
        let (_, updates, reads) = dispatch(0);
        assert!(reads.is_empty());
        assert_eq!(updates, [Update::Commit(String::new())]);
    }

    #[test]
    fn unsupported_notification_is_left_to_the_default_window_procedure() {
        let (result, updates, reads) = dispatch(0x8000_0000);
        assert_eq!(result, None);
        assert!(updates.is_empty());
        assert!(reads.is_empty());
    }
}
