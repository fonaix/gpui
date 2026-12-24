# NyaTerm standalone GPUI fork

## Windows startup App re-entry

Defer the `Application::run` and `run_embedded` launch callbacks to the next
foreground turn on Windows. Creating the first HWND can synchronously dispatch
frame, input, resize and move callbacks while the startup callback still holds
the app's mutable borrow, which previously left the window black and
unresponsive. `cargo check -p gpui` passed on Linux. Native Windows validation
on Windows 10 19041 remains required.

## Registry and texture regression coverage

Restored coverage for stale HWND mappings, re-registration and destruction,
and for native atlas allocation after a GPU validation error. Both targeted
tests passed on Windows x64 with the current registry and atlas APIs.

## Typed Windows shutdown queries

Share a callback slot between the legacy boolean API and a typed shutdown
query so applications can exclude logoff and servicing. Force critical
requests through and deduplicate block reason updates. On Windows x64,
48 targeted platform tests passed in isolated processes, including native
reason queries, cancellation and confirmation ordering. Release notes
passed verification. No real system shutdown was performed.

## Windows initial placement

Preserve maximized placement after launcher overrides without forcing a
minimized window to open or an inactive one to take focus. The isolated
first_show_preserves test failed on SW_SHOWNORMAL before the fix and passed
all seven startup commands on Windows x64 after the change.

## Windows shutdown (2026-12-20)

Restore the shutdown APIs lost during upstream synchronization. The hidden
broadcast window handles session queries and reports cancellation or confirmation
before the quit handler runs. Applications can register a Windows block reason.
Cross-checked gpui_platform_windows with --tests --features test-support and
the NyaTerm App call sites without test support on x86_64-pc-windows-gnu.
Native Windows execution is still required to verify OS shutdown behavior.

## Non-Windows builds (2026-12-20)

Register the window control callback on Windows and in builds that expose
TestWindow. Ordinary Linux builds failed because PlatformWindow lacked as_test.
Verified on Linux x64 with cargo check --locked -p gpui both with default
features and with --features test-support. The release notes check passed.

## Upstream synchronization (2026-12-20)

Rebased the nyaterm series from zed-industries/gpui@b0c463b31c2548c3387f92b499a9b180a73968be
onto zed-industries/gpui@b3503fcd910f715554969a4750b737d0d81e1654. The previous
tip 479d46bf8272153646a8c8aad76990e31e9567a6 remains at backup/nyaterm-20261220.

* Use upstream demand-driven Windows vsync, window registry, X11 URI
  preference and accessibility undo log. Delay disabling the modal owner
  until native window creation and drop registration succeed.
* Keep open_window_sync, input activity, capture cancellation, typed drag
  handoff, native file transfers, pointer lock, XIM, mutable textures and
  planar video. Adapt deferred overlays to frame records. Only windows
  hosting native children retain separate layer operations.
* Reviewed git range-diff against the previous series. Tested with Rust
  1.100.1 on Windows x64. GPUI library tests passed (832 passed, 3 ignored)
  and D3D11 passed including the planar video test with test-support.
  The combined Windows platform suite stalled in native window tests.
  Running each test in a fresh process passed (155 active tests passed,
  2 ignored entries). NyaTerm Debug
  startup, minimize and restore exercised the new scheduling path.
* Cross-checked Linux x64 X11, Wayland and WGPU test targets and macOS
  arm64 platform and Metal test targets using cargo check --tests with
  test-support (runtime_shaders on macOS). Native Linux and macOS runtime
  validation remains outstanding.


## X11 file drops (NyaTerm #1088)

Deepin File Manager advertises a plain text application label before the file
URIs. Prefer `text/uri-list` for both inline XdndEnter offers and XdndTypeList
properties. Preserve the first supported text type when the URI list is absent.

Linux x86_64, Rust 1.100.1. The preference regression failed with the old
first-match rule. All 82 tests passed with
`cargo +stable test -p gpui_platform_linux --lib --features gpui/test-support --locked -- --test-threads=1`.

## Upstream synchronization (2026-12-14)

Branch `nyaterm` rebased onto `zed-industries/gpui@b0c463b31c2548c3387f92b499a9b180a73968be`. Previous tip retained at `backup/nyaterm-20261214`. Preserve planar video, native drag, pointer lock and XIM across upstream shader and visibility changes. Linux GPUI, scheduler, WGPU and Linux platform library tests passed on rerun (890 passed, 11 ignored).
Windows explicitly requests maximization on first show and preserves the pending state during early snapshots. Retry only when the launcher left a normal visible window. Windows GNU x64 platform and D3D11 test targets passed cargo check. Native Windows restart testing remains outstanding.


## Upstream synchronization (2026-12-13)

Branch: `nyaterm`. Base: `zed-industries/gpui@5a8fc7705245321f2b099136710c4085c74b39ba`.
Previous tip `5a6716f0292612565c41d8bb8e47f0eb9b18d23e` retained at `backup/nyaterm-20261213`.

Handle pointer lock and cancellation alongside upstream touch events.
Retain native overlay routing when replaying flat layers, native window
registration and the virtual file drag backend. Upstream absolute path
tests check the paths actually delivered to the platform.

Rust 1.100.1, Linux x86_64: gpui, gpui_platform_linux, gpui_renderer_wgpu
and gpui_scheduler library tests with gpui/test-support: 854 passed,
11 ignored. Windows GNU x64 platform/D3D11 test compilation passed.
Apple ARM64 platform test compilation passed with DOCS_RS=1 placeholder
shaders. Native Windows/macOS behavior and Metal were not exercised.

## Previous notes

Branch: `nyaterm`. Upstream base: `zed-industries/gpui`
`1ff0c269d9816775888a5d0bfba6e6e8a4472311` (GPUI 0.3.0).
Migrated on 2026-12-10 from `nyakang/zed`
`abcd3fef5e5622bdd88e0e9bb7048bfa5da5316b`, based on Zed
`9a1128236c49bf49e3e866be655f129838ab6e7c`.

## Patch ownership

The concern-separated commits replay the effective NyaTerm series. Their commit
messages retain source revisions. Platform crates now use `gpui_platform_*`;
WGPU uses `gpui_renderer_wgpu`; DirectX atlas, renderer and shaders belong to
`gpui_renderer_d3d11`, not the Windows platform crate.

Preserved contracts:

- Mutable BGRA and planar video textures, explicit color conversion, strided
  dirty regions, fallible allocation and owned buffers retained until submission.
- Native child surfaces, regional/passive/modal overlays, cursor and input
  routing, modal-owner rollback, relative pointer locking and input activity.
- Deferred native file/directory drag promises and Windows copy-only clipboard
  streams with independent lifetimes.
- Accessibility rollback and simulation, macOS KVO/closed-window guards and
  native lifecycle fixtures, Linux XIM reconnection and input-context ownership.
- Cached-path translation and platform/headless image readback for regressions.

Standalone integration follows upstream atlas ownership, separated glyph/image
allocation and eviction. A per-tile ordered upload vector preserves initial
uploads plus all subsequent dirty regions and cancels them together on removal.
The regression renders to an actual WGPU target and reads pixels back.
Windows follows the new D3D11 session/target abstraction, including device
recovery, while keeping overlay composition and modal-owner restoration.

`App::open_window_sync` is an explicit native compatibility API. NyaTerm's
controller registers a window and workspace before returning its ID; it cannot
replace this with an unobserved task without changing session/activation routing.
This method invokes the upstream constructor directly on the application thread,
checks quitting and does not block on an executor. Upstream `open_window` retains
its asynchronous behavior. Native lifecycle fixtures exercise that async API.

## Superseded patches

- The Rust 1.99 scopeguard compatibility patch is omitted: standalone GPUI
  requires Rust 1.100 and retains upstream `DropGuard`.
- Upstream already contains the scheduler lock-order fix; retain that code and
  the fork regression.
- Historical CAMetalDisplayLink retirement code remains superseded by upstream
  CADisplayLink. Preserve independent logical-close guards and actual callback
  observations; do not revive the old implementation.

Historical rationale and earlier verification are in
[the Zed fork history](docs/nyaterm-zed-history.md). Those results describe the
old baseline, not verification of this standalone revision.

## Validation

Linux x86_64, Rust 1.100.1 (`cargo +stable`):

- `cargo check -p gpui -p gpui_platform -p gpui_platform_linux -p gpui_renderer_wgpu`: passed.
- `cargo test -p gpui -p gpui_platform_linux -p gpui_renderer_wgpu -p gpui_scheduler --lib --features gpui/test-support -- --test-threads=1`: 678 + 76 + 58 + 33 passed, two existing ignored tests. Includes actual dirty-region GPU pixel readback and immediate-window registration/quit checks.
- `cargo clippy -p gpui -p gpui_platform -p gpui_platform_linux -p gpui_renderer_wgpu -p gpui_scheduler --all-targets --features gpui/test-support`: passed.
- All Rust files changed from the upstream baseline pass scoped rustfmt.
- Windows GNU x64: `cargo check -p gpui_platform_windows -p gpui_renderer_d3d11 --tests --features gpui_platform_windows/test-support --target x86_64-pc-windows-gnu`: passed.
- Apple ARM64: `cargo check -p gpui_platform_macos -p gpui_platform_apple --tests --features gpui_platform_macos/test-support,gpui_platform_apple/runtime_shaders --target aarch64-apple-darwin`: passed.
  An external copy of upstream's host-gated cbindgen/stitch generator produced
  real runtime Metal source; no placeholder shaders or tracked build edits.

Cross compilation does not establish native Windows/macOS acceptance or native
D3D/Metal shader compilation. Before release, run the included visible macOS
lifecycle/KVO fixtures and Windows overlay, modal-owner, clipboard and planar
video fixtures on those operating systems. Linux tests do not replace them.

### Windows modal cursor ownership

A disabled owner can retain hover while its modal dialog receives mouse input.
Check native hover and enabled state before publishing a cursor on redraw, so
a button under the last owner position cannot override the dialog's text cursor.
Added a disabled-owner regression test. Windows GNU cross-check with tests
(`cargo +stable check --target x86_64-pc-windows-gnu -p gpui_platform_windows --tests`),
scoped rustfmt and release note checks passed on Linux. Native execution pending.

## Linux dialog concealment

On top of 00779571, restore xdg_toplevel attributes and wait for configure
before presenting a withdrawn window again. Only toplevels support withdrawal.
Validation on Linux includes the gpui_platform_linux library suite.

## Window content override

Replace roots before first layout, suppress overlays and cancel new path prompts during application locks. Regression coverage includes first paint and synchronous registration.

## Weston desktop-shell remap

Weston 14.0.2 (xdg_wm_base v5) did not configure an already configured
toplevel again after withdrawal, even with unset_maximized. Limit configure
reuse to this desktop-shell family. Validated two hide/reveal cycles on Weston
under Xvfb using WAYLAND_DEBUG. Both cycles detached the buffer and left the
output, then attached a fresh non-null buffer and entered the output again.
The first-frame override regression passed with the GPUI library suite (850
passed), Linux platform tests (94 passed), and Windows GNU test cross-check.

## Concealed macOS dialogs

Suspend the matching live AppKit session when hiding a dialog and restore
modality on reveal. Keep the NSWindow retained across delegate callbacks.
The aarch64-apple-darwin test cross-check, window rustfmt check and release
notes check passed on Linux. Native AppKit interaction still needs validation.

## Windows interactive presentation (#1530)

On nyaterm, require both a current-session WTS lock and console off before
suspending DwmFlush, invalidation and drawing. A remote or stale display-off
report can outlast bootstrap. Keep presenting all interactive frames and
queue a refresh on resume even across coalesced notifications. Retry failed
RedrawWindow calls only. Unknown lock state allows rendering.

Two policy tests passed on Linux and Windows GNU x64 all-targets cargo
check passed including the synthetic power and WTS message test. Native
Windows startup, RDP and S0 DWM power measurements remain outstanding.
