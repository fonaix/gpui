use super::super::Owned;
use gpui::{
    AppContext as _, Application, Bounds, Empty, QuitMode, TitlebarOptions, WindowBounds,
    WindowOptions, px, size,
};
use std::{cell::Cell, rc::Rc};
use windows::{
    Win32::{
        Foundation::{GENERIC_ALL, WAIT_OBJECT_0},
        System::{
            StationsAndDesktops::CreateDesktopW,
            Threading::{
                CreateProcessW, GetExitCodeProcess, GetStartupInfoW, PROCESS_INFORMATION,
                STARTF_USESHOWWINDOW, STARTUPINFOW, TerminateProcess, WaitForSingleObject,
            },
        },
        UI::WindowsAndMessaging::{
            GetForegroundWindow, IsIconic, IsWindowVisible, IsZoomed, PostQuitMessage, SW_SHOW,
            SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNA, SW_SHOWNOACTIVATE,
            SW_SHOWNORMAL,
        },
    },
    core::{HSTRING, PWSTR},
};

// STARTUPINFO affects the process's first ShowWindow. Use an isolated desktop
// so the test can observe real HWND placement without taking user focus.
#[test]
fn first_show_preserves_maximization_and_respects_inactive_windows() -> anyhow::Result<()> {
    let name = format!("gpui-first-show-{}", rand::random::<u64>());
    // SAFETY: Keep the private desktop alive through every child exit.
    let _desktop = unsafe {
        Owned::new(CreateDesktopW(
            &HSTRING::from(&name),
            None,
            None,
            Default::default(),
            GENERIC_ALL.0,
            None,
        )?)
    };
    let exe = std::env::current_exe()?;
    for show in [
        SW_SHOWNORMAL,
        SW_SHOWNOACTIVATE,
        SW_SHOW,
        SW_SHOWMAXIMIZED,
        SW_SHOWMINIMIZED,
        SW_SHOWMINNOACTIVE,
        SW_SHOWNA,
    ] {
        let mut desktop: Vec<_> = name.encode_utf16().chain([0]).collect();
        let mut args: Vec<_> =
            "gpui-test --ignored --exact window::tests::startup::startup_fixture"
                .encode_utf16()
                .chain([0])
                .collect();
        let info = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop.as_mut_ptr()),
            dwFlags: STARTF_USESHOWWINDOW,
            wShowWindow: show.0 as u16,
            ..Default::default()
        };
        let mut process = PROCESS_INFORMATION::default();
        // SAFETY: All strings are terminated and live through process creation.
        // The handles belong solely to this fixture and are closed by Owned.
        unsafe {
            CreateProcessW(
                &HSTRING::from(exe.as_os_str()),
                Some(PWSTR(args.as_mut_ptr())),
                None,
                None,
                false,
                Default::default(),
                None,
                None,
                &info,
                &mut process,
            )?;
            let _thread = Owned::new(process.hThread);
            let child = Owned::new(process.hProcess);
            if WaitForSingleObject(*child, 30000) != WAIT_OBJECT_0 {
                TerminateProcess(*child, 1)?;
                anyhow::bail!("startup fixture timed out for {show:?}");
            }
            let mut code = 1;
            GetExitCodeProcess(*child, &mut code)?;
            anyhow::ensure!(code == 0, "startup fixture failed for {show:?}: {code}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "subprocess fixture for first_show_preserves_maximization_and_respects_inactive_windows"]
fn startup_fixture() -> anyhow::Result<()> {
    let mut startup = STARTUPINFOW::default();
    // SAFETY: This test owns the output buffer.
    unsafe { GetStartupInfoW(&mut startup) };
    let show = i32::from(startup.wShowWindow);
    let minimized = show == SW_SHOWMINIMIZED.0 || show == SW_SHOWMINNOACTIVE.0;
    let inactive = show == SW_SHOWNA.0;
    let observed = Rc::new(Cell::new(None));
    let result = observed.clone();
    Application::with_platform(Rc::new(crate::WindowsPlatform::new(false)?)).run(move |cx| {
        cx.set_quit_mode(QuitMode::Explicit);
        let bounds = Bounds::centered(None, size(px(640.), px(480.)), cx);
        let handle = cx
            .open_window_sync(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Maximized(bounds)),
                    focus: !inactive,
                    native_child_surfaces: true,
                    titlebar: Some(TitlebarOptions {
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                |_, cx| cx.new(|_| Empty),
            )
            .unwrap();
        handle
            .update(cx, |_, window, _| {
                assert!(matches!(
                    window.inner_window_bounds(),
                    WindowBounds::Maximized(_)
                ))
            })
            .unwrap();
        // The show task is queued by open_window_sync before this observation.
        cx.spawn(async move |cx| {
            handle
                .update(cx, |_, window, _| {
                    let hwnd = super::window_hwnd(window);
                    // SAFETY: This callback owns the live window on its UI thread.
                    unsafe {
                        result.set(Some((
                            IsWindowVisible(hwnd).as_bool(),
                            IsIconic(hwnd).as_bool(),
                            IsZoomed(hwnd).as_bool(),
                            matches!(window.inner_window_bounds(), WindowBounds::Maximized(_)),
                            inactive && GetForegroundWindow() == hwnd,
                        )));
                        PostQuitMessage(0);
                    }
                })
                .unwrap();
        })
        .detach();
    });
    assert_eq!(
        observed.get(),
        Some((true, minimized, !minimized, true, false))
    );
    Ok(())
}
