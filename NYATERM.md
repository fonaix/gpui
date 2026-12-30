# NyaTerm standalone GPUI fork

## Test window pointer lock

Restore the TestWindow pointer lock methods lost during upstream synchronization.
Use the window's active state to gate acquisition and the existing blur handler
to revoke ownership. This lets NyaTerm exercise SPICE capture and release on
the headless test platform. Native backends are unchanged.

On Linux x86_64 the new test failed before the fix and passed across 20 seeds
afterwards. All 35 GPUI test context tests and the release notes check passed.

## macOS modal file panels (NyaTerm #1609)

In f1878477, present open and save panels as sheets on the active modal
window. A standalone panel could appear behind the connection editor and
receive no input. Cancel deferred requests if the modal owner changes,
disappears or already has a sheet. Ordinary windows keep standalone panels.

On Linux, cargo check and Clippy passed for the aarch64-apple-darwin
gpui_platform_macos test targets with test-support and runtime_shaders.
Formatting and release note checks passed. The three new native tests
still need to run under a macOS window manager.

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

## Wayland capability confirmation (#1398)

Expose whether an xdg toplevel has received and applied its
`wm_capabilities` event. NyaTerm uses this to keep minimize controls disabled
while an older compositor has not advertised its capabilities. `cargo check -p
gpui -p gpui_platform --lib` passed on Linux. The Linux platform test target
was compiled, but its existing `is_within_click_distance` test references a
missing helper unrelated to this patch.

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

## Linux dialog concealment

On top of 00779571, restore xdg_toplevel attributes and wait for configure
before presenting a withdrawn window again. Only toplevels support withdrawal.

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

## Secret-field IME composition (#1640, 2026-12-26)

Add `accepts_ime_composition` as a separate input capability. Masked fields keep ordinary text, paste and submit behavior while refusing IME composition. Windows cancels an in-flight composition before detaching the context. Wayland, X11 and macOS apply the same policy, with X11 evaluating the focused handler for each key event so focus transitions do not leave the connection-wide XIM gate stale.

Validated on Linux x86_64 with `CARGO_NET_GIT_FETCH_WITH_CLI=true cargo check --locked -p gpui -p gpui_platform -p gpui_platform_linux -p gpui_renderer_wgpu`. Native Windows, macOS and IME behavior still require platform smoke tests.

## Upstream synchronization (2026-12-26)

Merged `zed-industries/gpui@9b5c8f97` into the `nyaterm` series while retaining the synchronous window, clipboard, IME, hit-test, renderer and test-harness adaptations used by NyaTerm. The original tip is retained at `backup/nyaterm-sync-20261226-61e7a86097de`.

Linux x86_64, Rust 1.100.1: `cargo test --lib -p gpui -p gpui_platform_linux -p gpui_renderer_wgpu -p gpui_scheduler --features gpui/test-support,gpui_platform_linux/test-support` passed with 1029, 102, 59 and 70 tests. Windows, macOS and Wayland native runtime checks remain CI-only.

## X11 keyboard recovery after input-device re-enumeration (#1644, 2026-12-26)

Handle keyboard-related XInput hierarchy changes with a debounced XKB state
rebuild and bounded retry backoff. Preserve the last valid keyboard state while
devices settle, invalidate the XIM connection after recovery, clear stale
composition state, and retain pointer state when a transient device query is
empty. Added hierarchy and retry-policy unit coverage.

Validated with `cargo fmt --all -- --check`, `cargo clippy -p
gpui_platform_linux --all-targets -- -D warnings`, and `cargo test -p
gpui_platform_linux` on Linux x86_64. NyaTerm was launched under Xvfb and kept
running while an Xvfb slave keyboard was disabled and re-enabled. Physical USB
hotplug and suspend/resume validation remains required on an affected X11 host.

## Test fixture compatibility (PR #5)

Restore the existing Windows headless-window fixture's explicit
`native_child_surfaces: false` and the renderer fixture's neutral BGRA video
fields. Remove obsolete `drop` calls on accessibility checkpoints, whose
transactions are committed explicitly by `end_transaction`. These test-only
fixes unblock validation of the page-scroll patch without changing production
window or renderer behavior.

Validated on Linux x86_64 with Rust 1.100.0: GPUI's library suite (952 passed,
3 ignored), Linux platform library tests (104 passed, 1 ignored), and
`cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`.
The all-targets check includes the renderer fixture; Windows runtime validation
remains with CI.

## Configurable page-scroll overlap (PR #5, NyaTerm #1695)

On top of `29c2a6fd`, expose `PageScrollSettings` and convert page-sized
wheel deltas using the viewport minus a configurable overlap. Divs, uniform
lists, variable lists and axis-redirection use the same conversion. The
default keeps three text lines; zero preserves exact-viewport scrolling,
and non-page deltas retain their existing behavior. Kit consumers are
adapted separately in nyakang/gpui-kit#3.

Validated on Linux x86_64, Rust 1.100.0: 952 GPUI library tests passed
(3 ignored), 104 Linux platform tests passed (1 ignored), formatting,
release-note validation and workspace all-targets/all-features Clippy passed.
The old axis-routing regression was reproduced at 50px versus its stale
100px expectation. The new real-event test covers runtime changes, both axes
and redirection; disabling the overlap conversion makes it fail.
Windows one-screen wheel interaction and macOS runtime checks remain for CI
and affected-platform smoke tests.

## Windows SDK identifier in style checks (PR #5)

Allow the exact `FORMATETC.ptd` identifier in typos, retaining the Windows SDK
field name rather than changing production COM handling. The style job reached
this existing false positive after the page-scroll formatting fixes. Validated
with the same typos-cli 1.40.0 and configuration used by CI.

## Deterministic Windows test-platform launch (PR #5)

Keep the real Windows launch callback deferred for HWND reentrancy, but invoke
it synchronously on `TestPlatform`, selected with `App::is_test()`. The test
platform's run loop returns immediately; a queued launch otherwise outlives
its application handle and fails ownership, launch and focus tests. The
Windows CI exposed these failures only after its old constructors compiled.

Validated with the full Linux GPUI library suite (952 passed, 3 ignored),
workspace all-targets/all-features Clippy, and Windows GNU all-targets
`gpui_platform_windows` checking with D3D11. Windows CI reruns the original
failing ownership and launch tests after publication.

## Windows wgpu test prerequisite (PR #5)

Mark the dirty-region GPU readback test explicitly ignored on Windows, where
the hosted CI image has no usable wgpu headless adapter and the native
renderer is D3D11. The test remains runnable explicitly on a Windows machine
with that adapter; its assertions and Linux coverage are unchanged.
The native CI failure was `No usable headless GPU adapter found`; all-targets
Clippy and the Windows GNU check pass after declaring the prerequisite.

## Respect minimized first-show requests (PR #5)

Use the launcher's first-show request before correcting a requested maximized
restore state. Sending `SW_SHOWMAXIMIZED` immediately discarded minimized
launch intent. The existing isolated-desktop startup matrix reproduced that
regression in Windows CI; retain all of its minimized/maximized/inactive
assertions. Real launch callbacks remain deferred.

Validated with Windows GNU all-targets D3D11 checking, full Linux GPUI tests
and workspace Clippy. The existing native Windows startup matrix is rerun in
CI after pushing; a release-note fragment records the visible correction.
