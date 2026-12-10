#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Display-link lifecycle validation requires a visible macOS desktop");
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
    use gpui_platform_apple::display_link::test_support;
    use gpui_platform_macos::MacPlatform;
    use objc2::{
        msg_send,
        rc::{Retained, Weak, autoreleasepool},
        runtime::AnyObject,
    };
    use objc2_foundation::{NSDate, NSOperatingSystemVersion, NSProcessInfo, NSRunLoop};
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
        NestedRunLoop,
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
            if test_support::in_callback() {
                self.frames.set(self.frames.get() + 1);
                if self.close_in_render.replace(false) {
                    let closed = self.closed_from_frame.clone();
                    window.defer(cx, move |window, _| {
                        assert!(test_support::in_callback());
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

    async fn open(cx: &mut AsyncApp, right: bool) -> Fixture {
        let frames = Rc::new(Cell::new(0));
        let arm = Rc::new(Cell::new(false));
        let closed_from_frame = Rc::new(Cell::new(false));
        let render_frames = frames.clone();
        let render_arm = arm.clone();
        let render_closed = closed_from_frame.clone();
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
                move |_, cx| {
                    cx.new(|_| Surface {
                        frames: render_frames,
                        close_in_render: render_arm,
                        closed_from_frame: render_closed,
                    })
                },
            )
            .await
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
        nested_run_loop: bool,
    ) {
        window.on_next_frame(move |window, cx| {
            if !test_support::in_callback() {
                close_on_frame(window, victim, redraw, fired, nested_run_loop);
                return;
            }
            fired.set(true);
            if nested_run_loop {
                NSRunLoop::currentRunLoop()
                    .runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.003));
                assert!(test_support::in_callback());
            }
            if let Some(view) = redraw.and_then(|view| view.load()) {
                // AppKit can request a synchronous layer draw while another
                // window is updating. Closing afterwards must prevent any
                // queued frame work from restarting B.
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
        if !NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(NSOperatingSystemVersion {
            majorVersion: 14,
            minorVersion: 0,
            patchVersion: 0,
        }) {
            eprintln!("CADisplayLink unavailable; validation requires macOS 14+");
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
                        CloseMode::NestedRunLoop,
                    ] {
                        for _ in 0..100 {
                            let before = test_support::observation();
                            let first = open(cx, false).await;
                            let second = if matches!(
                                mode,
                                CloseMode::OtherWindow | CloseMode::SynchronousOtherWindow
                            ) {
                                Some(open(cx, true).await)
                            } else {
                                None
                            };
                            wait_until(cx, "real display-link frames", || {
                                first.frames.get() > 0
                                    && second.as_ref().is_none_or(|w| w.frames.get() > 0)
                            })
                            .await;
                            assert!(test_support::observation().callbacks > before.callbacks);
                            assert!(test_support::observation().created > before.created);

                            autoreleasepool(|_| {
                                cx.update(|cx| match mode {
                                    CloseMode::RenderDefer => first.arm.set(true),
                                    CloseMode::NextFrame
                                    | CloseMode::OtherWindow
                                    | CloseMode::SynchronousOtherWindow
                                    | CloseMode::NestedRunLoop => {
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
                                                    matches!(mode, CloseMode::NestedRunLoop),
                                                )
                                            })
                                            .expect("schedule frame closure");
                                    }
                                    CloseMode::OutsideFrame => {
                                        assert!(!test_support::in_callback());
                                        first
                                            .handle
                                            .update(cx, |_, window, _| window.remove_window())
                                            .expect("close outside display-link callback");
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
                                    "must close from a real display-link callback"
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
                            let after_close = test_support::observation();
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
                        println!("Display-link lifecycle: {mode:?}: 100 iterations passed");
                    }
                    passed.set(true);
                    cx.update(|cx| cx.quit());
                })
                .detach();
            });
        assert!(completed.get(), "native lifecycle test did not complete");
    }
}
