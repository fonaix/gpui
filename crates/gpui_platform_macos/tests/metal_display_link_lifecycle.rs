#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Metal lifecycle validation requires a visible macOS desktop");
    std::process::exit(77);
}

#[cfg(target_os = "macos")]
fn main() {
    native::run();
}

#[cfg(target_os = "macos")]
mod native {
    use gpui::{
        App, AppContext, Application, AsyncApp, Bounds, Context, IntoElement, QuitMode, Render,
        Window, WindowBounds, WindowHandle, WindowOptions, div, point, prelude::*, px, size,
    };
    use gpui_platform_apple::display_link::{MetalFrameSource, metal_update_in_progress, test_support};
    use gpui_platform_macos::MacPlatform;
    use objc2::{
        msg_send,
        rc::{Retained, Weak, autoreleasepool},
        runtime::AnyObject,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::{
        cell::Cell,
        rc::Rc,
        time::{Duration, Instant},
    };

    #[derive(Clone, Copy, Debug)]
    enum CloseMode {
        RenderDefer,
        NextFrame,
        OtherWindow,
        SynchronousOtherWindow,
        OutsideFrame,
    }

    struct Surface {
        frames: Rc<Cell<usize>>,
        close_in_render: Rc<Cell<bool>>,
        closed_from_frame: Rc<Cell<bool>>,
    }

    impl Render for Surface {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            // Keep demanding frames so the test cannot accidentally pass via
            // synchronous window.draw() on an unshown/offscreen window.
            window.request_animation_frame();
            if metal_update_in_progress() {
                self.frames.set(self.frames.get() + 1);
                if self.close_in_render.replace(false) {
                    let closed = self.closed_from_frame.clone();
                    window.defer(cx, move |window, _| {
                        assert!(metal_update_in_progress());
                        closed.set(true);
                        window.remove_window();
                    });
                }
            }
            div().size_full().bg(gpui::rgb(0x234567))
        }
    }

    struct Fixture {
        handle: WindowHandle<Surface>,
        view: Weak<AnyObject>,
        frames: Rc<Cell<usize>>,
        arm: Rc<Cell<bool>>,
        closed_from_frame: Rc<Cell<bool>>,
    }

    fn open(cx: &mut App, right: bool) -> Fixture {
        let frames = Rc::new(Cell::new(0));
        let arm = Rc::new(Cell::new(false));
        let closed_from_frame = Rc::new(Cell::new(false));
        let handle = cx
            .open_window(
                WindowOptions {
                    show: true,
                    focus: true,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(if right { 260. } else { 20. }), px(60.)),
                        size(px(200.), px(180.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|_| Surface {
                        frames: frames.clone(),
                        close_in_render: arm.clone(),
                        closed_from_frame: closed_from_frame.clone(),
                    })
                },
            )
            .expect("open visible native window");
        let view = handle
            .update(cx, |_, window, _| unsafe {
                let RawWindowHandle::AppKit(raw) = HasWindowHandle::window_handle(window)
                    .expect("native handle")
                    .as_raw()
                else {
                    panic!("AppKit handle required")
                };
                let view = Retained::retain(raw.ns_view.as_ptr().cast::<AnyObject>())
                    .expect("live native view");
                Weak::from_retained(&view)
            })
            .expect("observe native view");
        Fixture {
            handle,
            view,
            frames,
            arm,
            closed_from_frame,
        }
    }

    fn close_on_frame(
        window: &mut Window,
        victim: Option<WindowHandle<Surface>>,
        redraw: Option<Weak<AnyObject>>,
        fired: Rc<Cell<bool>>,
    ) {
        window.on_next_frame(move |window, cx| {
            if !metal_update_in_progress() {
                close_on_frame(window, victim, redraw, fired);
                return;
            }
            fired.set(true);
            if let Some(view) = redraw.and_then(|view| view.load()) {
                // AppKit can request a synchronous layer draw while another
                // window is updating. It must defer the whole draw, and the
                // following close must prevent that work from restarting B.
                let _: () =
                    unsafe { msg_send![&*view, displayLayer: std::ptr::null::<AnyObject>()] };
            }
            if let Some(victim) = victim {
                victim
                    .update(cx, |_, window, _| window.remove_window())
                    .expect("close other window");
            } else {
                window.remove_window();
            }
        });
    }

    async fn wait_until(cx: &mut AsyncApp, description: &str, mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if autoreleasepool(|_| ready()) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{description}: timeout; a visible, GPU-backed macOS desktop is required"
            );
            cx.background_executor()
                .timer(Duration::from_millis(10))
                .await;
        }
    }

    pub fn run() {
        if !MetalFrameSource::is_available() {
            eprintln!("CAMetalDisplayLink unavailable; validation requires macOS 14+");
            std::process::exit(77);
        }
        let completed = Rc::new(Cell::new(false));
        let passed = completed.clone();
        Application::with_platform(Rc::new(MacPlatform::new(false)))
            .with_quit_mode(QuitMode::Explicit)
            .run(move |cx: &mut App| {
                cx.activate(true);
                cx.spawn(async move |cx| {
                    for mode in [
                        CloseMode::RenderDefer,
                        CloseMode::NextFrame,
                        CloseMode::OtherWindow,
                        CloseMode::SynchronousOtherWindow,
                        CloseMode::OutsideFrame,
                    ] {
                        for _ in 0..100 {
                            let before = test_support::observation();
                            let first = autoreleasepool(|_| cx.update(|cx| open(cx, false)));
                            let second = matches!(
                                mode,
                                CloseMode::OtherWindow | CloseMode::SynchronousOtherWindow
                            )
                            .then(|| autoreleasepool(|_| cx.update(|cx| open(cx, true))));
                            wait_until(cx, "real Metal frames", || {
                                first.frames.get() > 0
                                    && second.as_ref().is_none_or(|w| w.frames.get() > 0)
                            })
                            .await;
                            assert!(test_support::observation().callbacks > before.callbacks);
                            assert!(test_support::observation().created > before.created);

                            let before_close = test_support::observation();
                            autoreleasepool(|_| {
                                cx.update(|cx| match mode {
                                    CloseMode::RenderDefer => first.arm.set(true),
                                    CloseMode::NextFrame
                                    | CloseMode::OtherWindow
                                    | CloseMode::SynchronousOtherWindow => {
                                        first
                                            .handle
                                            .update(cx, |_, window, _| {
                                                close_on_frame(
                                                    window,
                                                    second.as_ref().map(|w| w.handle),
                                                    second
                                                        .as_ref()
                                                        .filter(|_| {
                                                            matches!(
                                                                mode,
                                                                CloseMode::SynchronousOtherWindow
                                                            )
                                                        })
                                                        .map(|w| w.view.clone()),
                                                    first.closed_from_frame.clone(),
                                                )
                                            })
                                            .expect("schedule frame closure");
                                    }
                                    CloseMode::OutsideFrame => {
                                        assert!(!metal_update_in_progress());
                                        first
                                            .handle
                                            .update(cx, |_, window, _| window.remove_window())
                                            .expect("close outside Metal update");
                                        assert_eq!(
                                            test_support::observation().pending_invalidations,
                                            0
                                        );
                                    }
                                })
                            });
                            let victim = second.as_ref().unwrap_or(&first);
                            wait_until(cx, "closed native view release", || {
                                victim.view.load().is_none()
                            })
                            .await;
                            if !matches!(mode, CloseMode::OutsideFrame) {
                                assert!(
                                    first.closed_from_frame.get(),
                                    "must close from a real Metal callback"
                                );
                            }
                            if second.is_some() {
                                autoreleasepool(|_| {
                                    cx.update(|cx| {
                                        first
                                            .handle
                                            .update(cx, |_, window, _| window.remove_window())
                                            .expect("close survivor");
                                    })
                                });
                                wait_until(cx, "survivor native view release", || {
                                    first.view.load().is_none()
                                })
                                .await;
                            }
                            wait_until(cx, "retired Metal links", || {
                                test_support::observation().pending_invalidations == 0
                            })
                            .await;
                            let after_close = test_support::observation();
                            if !matches!(mode, CloseMode::OutsideFrame) {
                                assert!(
                                    after_close.deferred_invalidations
                                        > before_close.deferred_invalidations,
                                    "frame closure must exercise deferred invalidation"
                                );
                            }
                            assert_eq!(after_close.invalidated_during_update, 0);
                            assert_eq!(
                                after_close.created - before.created,
                                after_close.invalidated - before.invalidated,
                                "each source must invalidate exactly once"
                            );
                            cx.background_executor()
                                .timer(Duration::from_millis(50))
                                .await;
                            let drained = test_support::observation();
                            assert_eq!(
                                drained.callbacks, after_close.callbacks,
                                "no delegate callbacks after close"
                            );
                            assert_eq!(
                                drained.created, after_close.created,
                                "a closed window cannot restart a link"
                            );
                        }
                        println!("Metal lifecycle: {mode:?}: 100 iterations passed");
                    }
                    passed.set(true);
                    cx.update(|cx| cx.quit());
                })
                .detach();
            });
        assert!(completed.get(), "native lifecycle test did not complete");
    }
}
