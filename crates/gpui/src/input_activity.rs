use crate::{
    App, FileDropEvent, Pixels, PlatformInput, Point, PointerLockEvent, ScrollSource, Subscription,
    TouchPhase, WindowId, px,
};

/// Content-free classification of input received by an application window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputActivityKind {
    /// A keyboard key or modifier changed.
    Keyboard,
    /// A pointer button or its position changed.
    Pointer,
    /// A wheel, touch, or other direct gesture was received.
    Gesture,
    /// The platform edited or committed text, including IME and paste.
    Text,
}

/// An activity notification contains no keys, text, clipboard contents, or paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputActivity {
    /// The window receiving the input, including embedded native children.
    pub window_id: WindowId,
    /// The kind of activity.
    pub kind: InputActivityKind,
}

pub(crate) type InputActivityObserver = Box<dyn FnMut(InputActivity)>;

impl App {
    /// Observe input before propagation or shortcut interception can consume it.
    ///
    /// This passive callback cannot consume input or request a redraw. It runs on
    /// the UI thread, including from native child callbacks, and should only
    /// update lightweight activity state. Dropping the subscription removes it.
    pub fn observe_input_activity(
        &mut self,
        callback: impl FnMut(InputActivity) + 'static,
    ) -> Subscription {
        self.input_activity_observers.insert(Box::new(callback))
    }

    pub(crate) fn report_input_activity(&self, window_id: WindowId, kind: InputActivityKind) {
        self.input_activity_observers.retain(|callback| {
            callback(InputActivity { window_id, kind });
            true
        });
    }
}

#[derive(Default)]
pub(crate) struct InputActivityTracker {
    pointer: Option<Point<Pixels>>,
    touch: Option<(crate::TouchId, Point<Pixels>)>,
    modifiers: crate::Modifiers,
}

impl InputActivityTracker {
    fn moved(&mut self, position: Point<Pixels>) -> bool {
        self.pointer.replace(position) != Some(position)
    }

    pub(crate) fn classify(&mut self, event: &PlatformInput) -> Option<InputActivityKind> {
        use InputActivityKind::{Gesture, Keyboard, Pointer};
        match event {
            PlatformInput::KeyDown(_) | PlatformInput::KeyUp(_) => Some(Keyboard),
            PlatformInput::ModifiersChanged(event) => {
                let previous = std::mem::replace(&mut self.modifiers, event.modifiers);
                (previous != event.modifiers).then_some(Keyboard)
            }
            PlatformInput::MouseDown(event) => {
                self.pointer = Some(event.position);
                Some(Pointer)
            }
            PlatformInput::MouseUp(event) => {
                self.pointer = Some(event.position);
                Some(Pointer)
            }
            PlatformInput::MouseMove(event) => self.moved(event.position).then_some(Pointer),
            PlatformInput::PointerLock(PointerLockEvent::Motion { delta }) => {
                nonzero(delta.x, delta.y).then_some(Pointer)
            }
            PlatformInput::Scroll(event) if event.source == ScrollSource::Pointer => {
                let delta = event.delta.pixel_delta(px(1.));
                nonzero(f32::from(delta.x), f32::from(delta.y)).then_some(Gesture)
            }
            PlatformInput::Pinch(event) if event.phase != TouchPhase::Cancelled => {
                nonzero(event.delta, 0.).then_some(Gesture)
            }
            PlatformInput::Touch(event) => {
                let current = (event.id, event.position);
                let previous = self.touch.replace(current);
                match event.phase {
                    TouchPhase::Started | TouchPhase::Ended => Some(Gesture),
                    TouchPhase::Moved if previous != Some(current) => Some(Gesture),
                    _ => None,
                }
            }
            PlatformInput::FileDrop(
                FileDropEvent::Entered { position, .. } | FileDropEvent::Pending { position },
            ) => self.moved(*position).then_some(Pointer),
            PlatformInput::FileDrop(FileDropEvent::Submit { .. }) => Some(Pointer),
            // Touch-generated scrolls and clicks have already been observed at
            // their raw input boundary. Cancellation and lock state are not input.
            _ => None,
        }
    }
}

fn nonzero(x: f32, y: f32) -> bool {
    x.is_finite() && y.is_finite() && (x != 0. || y != 0.)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::{InputActivityKind, InputActivityTracker};
    use crate::{
        Context, EmptyView, InteractiveElement as _, IntoElement, KeyDownEvent, Keystroke,
        MouseButton, MouseDownEvent, MouseMoveEvent, PlatformInput, PointerLockEvent, Render,
        ScrollDelta, ScrollEvent, ScrollSource, Styled as _, TestAppContext, TouchPhase, Window,
        div, point, px,
    };

    #[test]
    fn stationary_pointer_and_internal_gestures_do_not_extend_activity() {
        let mut tracker = InputActivityTracker::default();
        let movement = PlatformInput::MouseMove(MouseMoveEvent {
            position: point(px(20.), px(30.)),
            ..Default::default()
        });
        assert_eq!(
            tracker.classify(&movement),
            Some(InputActivityKind::Pointer)
        );
        for _ in 0..10_000 {
            assert_eq!(tracker.classify(&movement), None);
        }
        for event in [
            PlatformInput::PointerLock(PointerLockEvent::Locked),
            PlatformInput::PointerLock(PointerLockEvent::Unlocked),
            PlatformInput::PointerLock(PointerLockEvent::Motion {
                delta: point(0., 0.),
            }),
            PlatformInput::Scroll(ScrollEvent::default()),
            PlatformInput::Scroll(ScrollEvent {
                delta: ScrollDelta::Lines(point(0., 1.)),
                source: ScrollSource::Momentum,
                ..Default::default()
            }),
            PlatformInput::Scroll(ScrollEvent {
                delta: ScrollDelta::Lines(point(0., 1.)),
                source: ScrollSource::Touch,
                ..Default::default()
            }),
        ] {
            assert_eq!(tracker.classify(&event), None);
        }
        assert_eq!(
            tracker.classify(&PlatformInput::Scroll(ScrollEvent {
                delta: ScrollDelta::Lines(point(0., 1.)),
                touch_phase: TouchPhase::Moved,
                ..Default::default()
            })),
            Some(InputActivityKind::Gesture)
        );
    }

    struct ConsumingView;
    impl Render for ConsumingView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        }
    }

    #[crate::test]
    fn activity_precedes_consumers_and_does_not_request_a_redraw(cx: &mut TestAppContext) {
        let count = Rc::new(Cell::new(0));
        let sink = count.clone();
        let subscription =
            cx.update(|cx| cx.observe_input_activity(move |_| sink.set(sink.get() + 1)));
        let (_, visual) = cx.add_window_view(|_, _| ConsumingView);
        visual.run_until_parked();
        visual.update(|window, cx| {
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position: point(px(10.), px(10.)),
                    ..Default::default()
                }),
                cx,
            );
        });
        assert_eq!(count.get(), 1);
        let _interceptor =
            visual.update(|_, cx| cx.intercept_keystrokes(|_, _, cx| cx.stop_propagation()));
        visual.update(|window, cx| {
            window.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke::parse("a").unwrap(),
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            );
            let updates = window.invalidator.update_count();
            cx.report_input_activity(window.window_handle().window_id(), InputActivityKind::Text);
            assert_eq!(window.invalidator.update_count(), updates);
        });
        assert_eq!(count.get(), 3);
        drop(subscription);
        visual.update(|window, cx| {
            cx.report_input_activity(window.window_handle().window_id(), InputActivityKind::Text)
        });
        assert_eq!(count.get(), 3);
    }

    #[crate::test]
    fn one_subscription_observes_distinct_windows(cx: &mut TestAppContext) {
        let observed = Rc::new(Cell::new(None));
        let sink = observed.clone();
        let _subscription =
            cx.update(|cx| cx.observe_input_activity(move |event| sink.set(Some(event.window_id))));
        let (_, first) = cx.add_window_view(|_, _| EmptyView);
        let first_id = first.update(|window, cx| {
            window.simulate_mouse_move(point(px(1.), px(1.)), cx);
            window.window_handle().window_id()
        });
        assert_eq!(observed.get(), Some(first_id));
        let (_, second) = first.add_window_view(|_, _| EmptyView);
        let second_id = second.update(|window, cx| {
            window.simulate_mouse_move(point(px(1.), px(1.)), cx);
            window.window_handle().window_id()
        });
        assert_ne!(first_id, second_id);
        assert_eq!(observed.get(), Some(second_id));
    }
}
