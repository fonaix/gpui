# NyaTerm fork notes

## Sync upstream GPUI (2026-12-01)

Rebase the NyaTerm patch series from fork
`09a3ce8a5212100818d5685a7a8cf60c2a3e5643` onto
`zed-industries/zed` main `9a1128236c49bf49e3e866be655f129838ab6e7c`.
The original series is retained at `backup/nyaterm-20261201`.

Upstream replaces CAMetalDisplayLink with CADisplayLink. The old Metal-specific
retirement/deferred-work patches are superseded, not layered onto the new
implementation; the historical entries below describe the old baseline.
Preserve the independent logical-close guards so callbacks cannot restore a
closed window's frame callback, restart it, or continue using native pointers.
Migrate the visible lifecycle fixture to actual CADisplayLink observations,
including nested-loop and cross-window closure, while retaining accessibility,
KVO, native overlays/textures, native drag/clipboard, input activity and XIM patches.
Move the Windows native-drag message to WM_USER + 0x100 to avoid the new upstream
presentability notification. Retain upstream initialization for pointer locking,
modal sessions and accessibility along with the fork fields.

Use scopeguard for entity-borrow cleanup because std::mem::DropGuard requires
Rust 1.100; NyaTerm remains compatible with Rust 1.99.1. A panic-unwind regression
checks that the entity lease is returned. Adapt test-only collection imports to
the upstream gpui_util split and Objective-C fixture allocation to typed Allocated.

Validation with Rust 1.99.1 on Linux:

- `cargo check -p gpui -p gpui_platform -p gpui_linux -p gpui_wgpu`: passed.
- `cargo test -p gpui -p gpui_linux -p gpui_wgpu --lib --features gpui/test-support -- --test-threads=1`:
  634 + 67 + 51 passed; two existing ignored tests.
- Apple ARM64 `cargo check -p gpui_macos -p gpui_apple --tests --features gpui_macos/test-support,gpui_apple/runtime_shaders --target aarch64-apple-darwin`:
  passed, including the migrated lifecycle/accessibility fixtures. The host-gated
  build script was reproduced externally to generate its real cbindgen header and
  runtime shader source, without placeholders or tracked build-script changes.
- Windows GNU x64 `cargo check -p gpui_windows --tests --features test-support --target x86_64-pc-windows-gnu`: passed.

`script/clippy -p gpui -p gpui_linux -p gpui_wgpu` (release, all targets/features, deny warnings) and scoped Rust formatting also pass.

Native macOS/Windows execution is not established by these cross checks.
GitHub rejected dispatch of the native workflow with HTTP 422, "Actions has been
disabled for this repository". Native lifecycle verification remains outstanding;
this sync does not claim to resolve every reported macOS display crash.

## Retire Metal links after native callback dispatch (2026-11-30)

NyaTerm #1252's latest crash ends in QuartzCore
`MetalLinkItem::needs_update_link` / `DisplayLink::dispatch_items`. Closing a
window from GPUI's render/effect cycle can invalidate its CAMetalDisplayLink
while QuartzCore is still dispatching it. GPUI's `window.defer` does not leave
that native callback. This matches the reproduction in
https://github.com/MurkyTheMurloc/gpui-fast/pull/13; it does not establish a fix
for the separate display-reconfiguration races in zed-industries/zed#66980.

Track nested delegate updates per thread. Pause and detach retired delegates,
retain their links, and invalidate on the main run loop outside all updates.
Retry if a nested native loop fires early. Drain retired links before deferred
work regardless of timer order. Outside an update, destruction stays immediate.
Defer complete synchronous draws/restarts during an update: pausing alone does
not permit CAMetalLayer::nextDrawable. Keep the renderer's attached restriction
until stopping outside the update. Closing permanently stops frame delivery;
callbacks must not restore themselves or restart a closed window.

Validation: scoped rustfmt and `git diff --check` pass. On Linux, Rust 1.99.1
checks of `gpui_apple` and `gpui_macos`, including tests with
`gpui_macos/test-support,gpui_macos/runtime_shaders`, pass for both
`x86_64-apple-darwin` and `aarch64-apple-darwin`. The host-gated build script
initially omitted shader output. An external copy of that script, with only its
host gate removed, generated the real cbindgen header and stitched shader source
for these type checks. No placeholder shader, native linking, Metal compilation,
or macOS execution is claimed. Existing Objective-C macro comma warnings remain.
The native GitHub Actions dispatch was attempted and rejected with HTTP 422:
`Actions has been disabled for this repository`, despite the permissions API
reporting enabled. Native lifecycle validation remains required, particularly
on the reported macOS 14.8.9 Intel machine.

The harness-free `metal_display_link_lifecycle` fixture opens visible windows,
requires observed Metal delegate callbacks, and repeats render/effect deferral,
on-next-frame self-close, cross-window close, reentrant synchronous draw followed
by close, and outside-callback close 100 times each. It checks native view release,
one invalidation per source, no invalidation during updates, no pending retired
links, and no late callbacks/restarts. Unsupported/headless runs fail explicitly.
The dedicated workflow runs Apple compilation, the nested/unwind guard test,
this fixture and the existing accessibility/KVO fixture on Intel and ARM macOS.
The hidden-window accessibility fixture remains separate evidence only.

## Correct the initial #1252 patch (2026-11-30)

Revision 2d9ebf2051 moved frame-source teardown ahead of `renderer.destroy`,
but the Metal renderer's `destroy` is empty. That change did not establish a
fix for the reported QuartzCore crash. Restore the previous order and the
20-iteration accessibility fixture: its hidden windows never start a Metal
display link, so increasing its iterations did not test this failure.

The earlier Linux `cargo check -p gpui_macos -p gpui_apple --tests` excluded
the Apple implementations through crate-level cfg. It is not native validation.
Correction validation: `git diff --check`; no macOS runtime result is claimed.

## Native child activity on Windows (2026-11-29)

Observe keyboard, text, pointer and wheel messages destined for a registered
GPUI window's child HWND before accelerator translation or native controls can
consume them. Deliver only an activity kind through the platform callback; do
not synthesize input, touch GPUI Entities, or change ActiveX/remote input routing.
Deduplicate stationary child pointer motion. Reuse the existing process-owned
window registry and message drains; no additional global hook is installed.

Validation: `cargo +1.99.1 check -p gpui_windows --target x86_64-pc-windows-gnu`
passed on Linux with MinGW. Windows Native RDP runtime validation remains needed.

## Trackpad momentum is not activity (2026-11-29)

Mark AppKit's post-gesture scroll momentum as `ScrollSource::Momentum`, preserving
scroll delivery while excluding autonomous momentum from user-activity tracking.
The activity classifier regression covers nonzero platform momentum as well as
GPUI-generated touch momentum. Final Linux x86_64 validation with Rust 1.99.1:
`cargo test -p gpui --lib --features test-support --no-default-features` passed
528 tests (two ignored). AppKit behavior requires macOS runtime validation.

## Input activity observation (2026-11-29)

Reason: NyaTerm #1390 counted selected business callbacks as activity, so terminal
mouse handlers that consumed events could leave the idle-lock deadline unchanged.
Expose a passive, content-free `App::observe_input_activity` subscription before
input propagation. Observe platform IME edits and paste separately from model
changes and read-only IME queries. Deduplicate stationary motion, ignore generated
touch momentum and pointer-lock lifecycle events, and never notify or repaint
from the observer itself.

Validation: Linux x86_64, Rust 1.99.1: all 527 GPUI library tests passed (two
ignored) before the extra IME regression; the four focused activity tests then
passed, including IME/paste versus model changes, consumed input, two windows,
subscription disposal, and no redraw from notification.

## Upstream synchronization (2026-11-25)

- Upstream base: `05c93905c57a70f4177a59281dd096ddcaf4a3fd` (zed-industries/zed, main).
- Previous published head: `5591fbd2d0ef56b9469e22216b9a91d833eb8282`.
- Preserved remote backup: `backup/nyaterm-20261125-5591fbd2`.

Preserve all NyaTerm input, clipboard, overlay, texture and platform patches. Integrate upstream native views with overlay scene classification, deferred content masks and the guarded macOS accessibility adapter. Replace three trim_prefix calls with equivalent strip_prefix fallbacks for NyaTerm Rust 1.99.1. The earlier NVIDIA/AMD DLL helpers remain removed as upstream intended.

Linux x86_64, Rust 1.99.1: GPUI library tests with test-support passed (524 passed, two ignored); gpui_platform/gpui_linux/gpui_wgpu checks passed; both owned-upload lifetime and atomic-validation tests passed. GitHub Actions is disabled for this fork, so dispatch was rejected. Windows/macOS native validation was not run.

## Current upstream sync (2026-11-14)

- Upstream base: `f0fa51bb510fc91f6da7ec55f3e0f317f1f975ec` (`https://github.com/zed-industries/zed`, `main`).
- Previous published revision: `fb876e285d05f9df66bd01fb60ce3d4fcdb946d4`.
- Preserved backup: `backup/nyaterm-20261114`; branch: `nyaterm`.

Retain the NyaTerm native overlay, input, accessibility, cursor and platform patches. Adapt recorded scene layers to upstream ordering and preserve animation IDs and elapsed poses when replaying/splitting native child surfaces. Use the upstream blanket IntoElement implementation. Expose Path bounds and translation without rebuilding monotone curves, preserving winding and binning at different scales. Drop the obsolete formatting-only patch.

Windows, Rust 1.99.1: GPUI library tests with test-support passed (467 passed, two ignored), including path translation and animated overlay replay. Combined NyaTerm workspace check passed using local fork sources. macOS/AppKit and Linux native behavior remain untested on this Windows machine.

Earlier dated sections below describe historical revisions and validation.


## 2026-11-13 accessibility before attachment and during deallocation

Native accessibility selectors are installed on GPUIView itself now, so AppKit
may call them before windowState is attached. Use an optional state lookup and
fall back to NSView for that interval. Clear the ivar before releasing its Rc
in dealloc so synchronous teardown queries cannot read a dangling attachment;
partially initialized views may also deallocate safely. Add a native fixture
that allocates, queries and releases a GPUIView without a MacWindow.

Validation: touched-file rustfmt and git diff --check pass. GitHub's Actions
permissions endpoint reports enabled, but workflow dispatch rejects execution
with HTTP 422, "Actions has been disabled for this repository." Native macOS
compilation and tests have not run; no Touch Bar or VoiceOver result is claimed.

## 2026-11-13 native accessibility lifecycle regression

Add a harness-free macOS integration executable so AppKit runs on the process
main thread. For twenty real windows per mode, exercise inactive and activated
adapters, queries during an App borrow, tree rendering, KVO on GPUIView and its
content view, queries after GPUI close, notification delivery/removal after
close, and bounded weak-reference checks for native view release. Run again
with accessibility forcibly disabled. No external SSH server is involved.
The macOS branch CI runs both modes with a ten-minute timeout.

Validation before publication: Rust 1.99.1 rustfmt and git diff --check pass on
Windows. Native execution awaits macOS CI. Physical Touch Bar closure and
VoiceOver focus/reading, plus NyaTerm upload integrity, remain manual acceptance.

## 2026-11-13 Touch Bar KVO-safe accessibility teardown

Backport zed-industries/zed#65186 (reviewed head
`8880559852fb2fd2cb8e331cf4e8ac2983301407`) for nyakang/nyaterm#1262.
Use accesskit_macos 0.26.3's plain Adapter on GPUIView and implement the
children, focused-element and hit-test selectors on that view. Do not dynamically
subclass or restore the content view's Objective-C class: doing so on close can
corrupt AppKit Touch Bar KVO observation and abort the application.

Preserve this fork's Rc window ownership, hidden-cursor cleanup and frame-source
teardown. Clone the separate AccessKit state before invoking it, release the
adapter borrow before raising native events, and fall back to NSView on query
reentry or after teardown. The plain adapter keeps a weak view reference, so
removing the subclassing adapter also removes its strong view ownership cycle.
No public API or dependency version changes.

Validation before publication: touched Rust files pass Rust 1.99.1 rustfmt;
`git diff --check` passes. Native macOS compilation, lifecycle tests and physical
Touch Bar/VoiceOver acceptance are pending; Windows cannot validate AppKit.

## 2026-11-06 reentrant native window-control hit testing

Publish the current `WindowControlArea` through a window-owned
`Rc<Cell<Option<WindowControlArea>>>`. The synchronous native callback only
reads this projection, rather than trying to borrow App again during input
handling. Mouse dispatch publishes before outside-press and cursor callbacks;
completed frame swaps republish against their own hitboxes. Preserve the
existing first-match ordering and occlusion behavior, with `None` before any
frame has been produced. No platform callback signature changes.

Validation: Linux GPUI library suite in the consuming-dependency workspace:
446 passed, zero failures, two ignored. The regression invokes native control
hit testing while App is already mutably borrowed, covers Drag/Close/Max/Min
and ordinary content, and checks control movement and occlusion changes
without pointer movement. The new platform accessibility tests also pass.
Touched-file rustfmt and git diff --check pass. Windows backend and GPUI tests
are configured in the branch CI, but dispatch returned HTTP 422 because
Actions is disabled for this fork. Windows automated tests and real
titlebar/settings/native RDP acceptance remain unverified; no Windows
execution endpoint is available.

## 2026-11-06 platform accessibility regression support

Limit the client-activation regressions to native targets, matching the
test-context helpers' non-wasm API boundary. This changes only test selection;
the native regression path and production behavior stay the same.
Validation after the guard: both native accessibility-client tests passed;
touched-file rustfmt and `git diff --check` passed.

Test windows retain the normal accessibility callbacks, invoked outside the
window lock. `VisualTestContext::activate_accessibility() -> bool` connects a
simulated client and draws the real tree;
`VisualTestContext::simulate_accessibility_action(accesskit::ActionRequest)`
routes requests through the normal platform callback and draws after queued
updates. Both additions belong to test support and exclude wasm. They let
consumers reproduce focus-tree failures instead of inspecting only projected
component semantics. A test-only native control callback accessor also permits
borrow-reentrancy checks.

Validation: the consuming-dependency validation workspace ran the GPUI library
suite on Linux with Rust 1.99: 446 passed, zero failures, two ignored. This
includes callback activation/action delivery while App is mutably borrowed,
disabled accessibility, and native control tests in the next patch. Touched
Rust files pass rustfmt and git diff --check. Windows native library tests are
configured in the branch CI, but dispatch returned HTTP 422 because Actions
is disabled for this fork. Those tests and real Windows settings/RDP
acceptance remain unverified; no interactive Windows endpoint is available.

## Current fixed upstream sync (2026-11-03)

Replayed the file export/promise, dynamic texture, cursor, gesture cancellation, modal owner, IME and native overlay patches onto `f4d40a2ccb88dd660abd81b85256c0ffe7e25efb`.
Upstream's objc2 Metal migration now supplies fallible texture allocation; the obsolete raw Metal allocation workaround is replaced by that implementation, while DirectX allocation hardening remains.
Stride-aware updates use the new validated Metal upload path.
Deferred native overlays retain upstream entity-access tracking during both prepaint and paint.
The old import-only formatting commit is replaced by rustfmt on the merged imports.

DirectComposition starts with the actual lower target and `above_children = false`.
The OS-backed regression now invokes the same constructor path and checks repeated lower/upper switching against Windows' per-layer target uniqueness.
Alternate targets, failure rollback and device recovery remain intact.
Cursor state is released before calling back into AppKit.
The upstream ScrollEvent/ScrollSource input contract is preserved.

Windows x64: `cargo test -p gpui --lib --features test-support -- --test-threads=1` passed 428 tests (2 ignored); the corresponding `gpui_windows` command passed 60 (1 subprocess fixture ignored); `cargo check -p gpui_platform` passed.
The Windows workflow runs the complete suites serially.
These tests cover native HWND overlays, constructor/layer switching, cursor ownership, IME, drag cancellation and texture state; they do not establish real RDP rendering, focus, pointer or clipboard acceptance.
macOS Metal/file promises, Linux native backends and real server sessions have not been validated locally for this revision.
Older validation sections describe their dated baselines.

Previous published revision: `597ca983eb6facf1a8528a56204aeeb7c857eaf6`.
Backup: `backup/nyaterm-20261103`.

## 2026-11-05 modal dialogs above native overlays

`sync()` raised the input popup to `HWND_TOP` on every owner frame. Both overlay
popups and a `WindowKind::Dialog` share one owner, so a modal layer's full-client
input region sat above the dialog: its clicks went to the disabled owner and
SetFocus pulled keyboard focus off the dialog, which left NyaTerm unusable once a
native RDP session had enabled overlay mode. The visual and input popups are now
placed directly above their owner (show first, since showing a hidden window
raises it), the input popup is hidden while the owner is disabled, `WM_ENABLE`
re-syncs, and forwarded pointer input is dropped for a disabled owner.

Validation: Windows x64 `cargo test -p gpui_windows --lib --features test-support
-- --test-threads=1` passed 61 tests, zero failed, one ignored, three consecutive
runs. The new real-HWND regression fails on the previous `sync()` and checks a
disabled owner, an owned dialog, and the overlay pair. `cargo check -p
gpui_platform`, scoped rustfmt and `git diff --check` passed. Real RDP acceptance
is performed in the consuming NyaTerm application.

## 2026-11-03 native child cursor ownership

Preserve the target HWND from WM_SETCURSOR and return FALSE without setting
GPUI's cursor for a native child or descendant. Asynchronous style changes and
hide/restore paths also check WindowFromPoint before calling SetCursor, so a
GPUI redraw cannot replace mstscax's independently managed pointer. Owned popup
menus retain GPUI cursor handling, and non-client resize cursors retain their
existing default processing. No native mouse input is synthesized or replayed.

Optional `gpui::native_cursor=trace` diagnostics report only numeric HWNDs,
focus/cursor handles, and hit-test values; they are off at normal log levels.

Validation: Windows x64 `cargo test -p gpui_windows --lib --features test-support
-j 2 -- --test-threads=1` passed 58 tests, zero failed, one ignored. The new real
HWND regression checks nested children, owner windows, owned popups, and hidden
cursors. Scoped rustfmt and git diff --check passed. The available desktop
control services report a missing native pipe, so real RDP pointer appearance,
clipboard interaction, and cross-DPI acceptance remain for the consumer.

## 2026-11-02 native child input thread observation

Use a UI-thread low-level mouse hook, filtered to descendants of the registered
owner, for outside-click notification. ActiveX input can live on private threads;
the previous UI-thread WH_MOUSE hook missed real RDP clicks, leaving GPUI menus
open even after native mouse input was restored. The callback runs on the
installing thread, keeps Rc state thread-bound, does not consume the click, and
does not replay input into the control.

Validation: 57 serialized Windows library tests passed, zero failures, one
ignored; rustfmt and whitespace checks passed. NyaTerm real RDP validation of the
preceding revision confirmed left/right clicks and overlay drawing, and exposed
the outside-click gap fixed here. Final acceptance follows in the consumer.

## 2026-11-02 native overlay pointer routing

Separate the DirectComposition visual popup from a regioned input popup.
The visual window uses layered pointer transparency, including passive tooltips;
the input window only covers interactive GPUI regions. HTTRANSPARENT on the
previous full-window popup did not deliver actual mouse presses to the RDP
control, although its keyboard input and drawing worked. No mouse events are
replayed into the native control. Empty regions remove the input popup from
hit testing, and updated regions replace the previous region at the current DPI.
Both HWND contexts survive reentrant messages and are invalidated on owner exit.

Validation: serialized Windows library tests passed 57 tests, zero failures,
one ignored, including actual GDI region scaling/replacement and destruction of
both popups. rustfmt and git diff --check passed. Real RDP mouse and overlay
acceptance is performed in the consuming NyaTerm application after pinning.

## 2026-11-02 native child owner redirection

The lower composition target alone did not expose ActiveX pixels in NyaTerm's
real Windows session. Its owner also opted out of legacy HWND redirection with
`WS_EX_NOREDIRECTIONBITMAP`. Windows rejects changing this flag after creation.

Add `WindowOptions::native_child_surfaces` (default false, Windows only in
effect), forward it through `WindowParams`, and retain owner redirection when
requested. Entering native overlay mode on an unredirected owner now returns an
actionable error instead of accepting an invisible child. NyaTerm opts in for
its workspace and smoke windows; normal GPUI windows keep their existing style.

Validation: Windows x64 `cargo test -p gpui_windows --lib --features test-support
--locked -j 1 -- --test-threads=1` passed 56 tests, with one ignored. This includes
the real HWND rejection and redirected-owner lifecycle regressions. Serialized
execution avoids contention in the existing OS clipboard test. Real RDP pixels
and interaction are verified separately by the consuming application.

## 2026-11-02 native child composition order

NyaTerm's ActiveX control reported Connected and LoginComplete, with a visible
drawing HWND, while GPUI's connecting placeholder remained on screen. The owner
DirectComposition target used `topmost = true`, which composites it above all
HWND children regardless of their Win32 visibility or sibling order.

When native child mode is enabled, move only the owner's composition tree to
the lower target. Scoped overlays keep their separate owned popup above the
children. Restore the owner's upper target when native mode is disabled, and
preserve the selected order after device recovery. Keep both target objects for
repeated switches. A visual cannot be a root on both targets: detach the old root
before attaching the new one, and commit the two changes together. Roll back the
roots if committing the switch fails; both targets retire with the window.

Validation: Windows x64 `cargo test -p gpui_windows --lib --features test-support
--locked -j 1` passed 55 tests, with one ignored. The native composition regression
asks the OS which target layer is occupied and exercises repeated/idempotent
switches without a server or visible window. Real remote pixels and input are
validated by the consuming NyaTerm application after pinning this patch.

## 2026-11-02 Windows owned overlay composition

Present overlay primitives in a transparent, nonactivating popup owned by the
GPUI window, with DirectComposition and the same D3D device, atlas and pipelines.
Interactive regions use client coordinates; other pixels return HTTRANSPARENT.
A per-thread mouse hook observes presses targeting native descendants before
their original delivery, without global hooks or replay. Owner movement, DPI,
visibility and minimization synchronize the popup. Device recovery retains its
HWND and rebuilds composition resources; persistent presentation failures are
reported through the native-surface capability check.

Validation: Windows x64 NyaTerm workspace check and five GPUI native-overlay
tests passed. The standalone ActiveX smoke reached strict system certificate
verification; the server certificate was rejected. Real remote pixels, IME,
cross-monitor behavior and repeated native HWND lifecycle acceptance have not
been claimed and are deferred to the consuming application's hardware tests.

## 2026-11-02 native child overlay scopes

Split a single window scene into owner and native overlay layers while retaining
layout, focus, dispatch and cached primitives. Deferred content inherits its
input policy; prompt/modal input covers the client, tooltip and drag previews
are passive, and menu controls contribute only their own input regions. Full
viewport positioning shells in regional scopes do not intercept input. Native
child presses are observed before delivery without replaying them.

Validation: Windows x64 `cargo test -p gpui --lib native_overlay` passed five
tests for scene cache/layer replay, input regions, passive hit testing, modal
blocking, outside press ordering/single dispatch, and passive focus retention.
The consuming NyaTerm workspace check also passed with the editable fork.
Real RDP/IME interaction acceptance remains with the consuming application.

## 2026-10-29 Windows IME composition caret notifications

Windows IMEs may send `WM_IME_COMPOSITION` with `GCS_CURSORPOS` alone when
moving within uncommitted text. GPUI previously forwarded preedit only when
`GCS_COMPSTR` was also present, leaving terminal caret and candidate geometry
stale. Dispatch now reads the current composition for either flag and forwards
one text/selection update, retaining the existing cursor compatibility policy,
result ordering, and cancellation behavior. No public interface changes.

Validation on Windows: `cargo test -p gpui_windows --features test-support
--lib ime_composition_tests --target-dir E:/Projects/Rust/nyaterm/target`
passed all 4 tests. The tests cover cursor-only, combined/text-only, commit,
combined result/preedit ordering, cancellation, and unrelated notifications.
Interactive input-method testing is tracked by the consuming application.

## 2026-10-14 safe Windows internal drag targets

Internal drag routing previously read the HWND under the pointer's
`GWLP_USERDATA` as a Rust `Weak<WindowsWindowInner>`, even for another process.
Electron windows commonly populate that slot, so hovering an internal component
over VS Code could dereference a foreign address. Window lookup now upgrades
only weak references registered on the creating UI thread; `WM_NCDESTROY`
unregisters before callbacks. Routing also rejects another GPUI platform instance.
The native window procedure retains ownership of its own user-data allocation.

Validation on Windows: `cargo test -p gpui_windows --features test-support
internal_drag --lib` passed 4 tests (one additional ignored subprocess fixture
is executed by its parent test). Coverage includes hidden non-GPUI windows with
invalid nonzero user data, a real foreign-process HWND, expired/unregistered and
reused registry keys, and lookup from a different UI thread. Interactive NyaTerm
gestures are validated separately by the consuming application.

This branch carries [NyaTerm](https://github.com/nyakang/nyaterm)'s local changes
to GPUI on top of an unmodified upstream base.

- Fork: <https://github.com/nyakang/zed>
- Upstream: <https://github.com/zed-industries/zed>
- Base revision: `f4d40a2ccb88dd660abd81b85256c0ffe7e25efb` (fixed upstream target, 2026-11-03)
- Branch: `nyaterm`
- Crates touched: `gpui`, `gpui_apple`, `gpui_wgpu`, `gpui_windows`,
  `gpui_linux`, `gpui_macos`, and `gpui_web`. Nothing else in the workspace is
  modified, and no dependency is added, so `Cargo.lock` is unchanged.

NyaTerm consumes `gpui` and the platform renderer crates from one coherent
snapshot, and needs a mutable texture it can update per dirty region for the
remote desktop surface. Without it a framebuffer update rebuilds a `RenderImage`
and clones the entire framebuffer for every frame.

## Patches

1. `feat(gpui): allocate and update mutable atlas textures` — `DynamicTexture`
   and `DynamicTextureId`, `AtlasKey::DynamicTexture`, and a new
   `PlatformAtlas::update` implemented by all five atlases (Metal, WGPU,
   DirectX, Linux headless, test). Uploads are stride-aware, so a caller can
   pass rows sliced out of a larger framebuffer, and every backend validates the
   extent, stride, payload length and destination rectangle before writing.
2. `feat(gpui): add the Window dynamic-texture API` — `create_dynamic_texture`,
   `update_dynamic_texture`, `paint_dynamic_texture` and
   `remove_dynamic_texture`.
3. `test(gpui): cover strided dirty-region uploads` — asserts a strided 2x2
   update into a 4x4 texture leaves every pixel outside the rectangle unchanged.
4. `fix(gpui_windows): release a modal dialog's disabled owner if creation fails`
   — `WindowKind::Dialog` disables its owner as soon as `GetActiveWindow`
   resolves it, and six fallible steps follow before a `WindowsWindow` exists to
   own that responsibility. Any early return left the owner disabled for the
   lifetime of the process, because `Drop for WindowsWindow` never runs and so
   the `WM_DESTROY` handler that re-enables the owner is never reached.
   `DisabledOwnerGuard` makes the handover a single step.
5. `feat(gpui_windows): warn when a Dialog has no window to own it` — an invalid
   `GetActiveWindow` left `Dialog` silently non-modal (and, without an owner,
   holding a taskbar button of its own) while still returning `Ok`.
6. `feat(gpui): add a hidden cursor style` — adds `CursorStyle::Hidden` as a
   hitbox-scoped cursor style. Windows uses a null `HCURSOR`, X11 reuses its
   persistent invisible cursor, Wayland clears the pointer surface, macOS uses
   a cached transparent `NSCursor`, and Web maps the style to CSS `none`.
7. `fix(gpui_windows): route internal drags across app windows` — while Win32
   mouse capture keeps delivering a typed GPUI drag to its source HWND, resolve
   the root GPUI window under the screen-space pointer, translate coordinates
   using that window's DPI, and deliver move/up to its existing input callback.
   Ordinary capture is unchanged because routing is gated by GPUI's active
   internal-drag state; dropping over another process or the desktop remains a
   source-window cancellation.

## Not carried here

Nothing. The old NyaTerm `vendor/zed` snapshot was byte-identical to this branch
apart from its own `NYATERM_VENDOR.md`. In particular `livekit.yaml` and
`crates/collab/.env.toml` match upstream exactly, so there is nothing
NyaTerm-local about them to keep out of this branch.

## Validation

The branch first merged upstream `63b29c2edd` after the original patch series
was based on `801c087af2`. Four conflicts required manual resolution:

- `crates/gpui/src/platform.rs` moved atlas bookkeeping into `AtlasState` and
  changed `get_or_insert_with` to take an owned key. The resolution keeps that
  model, adds a read-only tile lookup, and carries `PlatformAtlas::update` on
  the platform atlas rather than its backend.
- `crates/gpui/src/platform/test/window.rs` keeps the upstream shared headless
  atlas for ordinary test windows and retains a focused pixel-recording atlas
  for dirty-region validation.
- `crates/gpui/src/window.rs` keeps upstream visibility and text-system changes
  while adapting the dynamic-texture calls to the owned-key atlas API.
- `crates/gpui_linux/src/linux/headless/window.rs` now uses GPUI's shared
  `HeadlessAtlas`; the duplicate NyaTerm-local implementation was dropped.

Metal, WGPU, and DirectX updates were moved into their `PlatformAtlas`
implementations to match the new upstream split between atlas state and backend
allocation. The hidden-cursor and Windows dialog-owner patches merged without
content conflicts.

On Windows 11 at the new base:

```sh
cargo check -p gpui -p gpui_platform -p gpui_windows
cargo test -p gpui strided_update_preserves_pixels_outside_the_dirty_rectangle
cargo fmt -p gpui -p gpui_platform -p gpui_windows -p gpui_apple \
  -p gpui_linux -p gpui_web -p gpui_wgpu -- --check
```

All pass. Rust reports only the MSVC linker messages emitted while producing
proc-macro import libraries. `gpui_apple` (Metal) and `gpui_linux` cannot be
compiled on this host, so those two `update` implementations rest on
`.github/workflows/nyaterm.yml`, which checks `gpui_wgpu`/`gpui_linux` on Linux
and `gpui_apple` on macOS.

The hidden-cursor patch was additionally checked on Windows 11 with
`cargo check -p gpui -p gpui_platform -p gpui_windows`. Its focused
`gpui_windows` unit test is present, but the crate's test configuration currently
fails before running tests because `gpui_windows::WindowsWindow` exposes the
test-only `render_to_image` method while the selected `gpui::PlatformWindow`
trait does not. The normal library check is clean; Linux, macOS, and Web
exhaustive cursor matches are covered by the branch workflow.

The owner-disabled rollback is not covered by a test: it needs one of six Win32
calls inside `WindowsWindow::new` to fail, and none of them is injectable from
outside the function. It was reviewed against `handle_destroy_msg`
(`crates/gpui_windows/src/events.rs`), which is the only other place that
re-enables an owner, so that both paths do the same two things in the same order.

The 2026-09-22 merge to `f25434f3c5` applied without conflicts. It carries the
upstream X11 expose recovery and WGPU atlas bind-group cache changes alongside
the NyaTerm dynamic-texture implementations.

The cross-window internal-drag patch was checked on Windows 11 with:

```sh
cargo check -p gpui -p gpui_platform -p gpui_windows
cargo test -p gpui typed_drag_can_be_handed_to_another_window
cargo fmt --all -- --check
```

The focused test starts a typed drag in one GPUI window and dispatches the move
and release through a second window, asserting that the second window consumes
the payload and that the application-global drag state is cleared.

## 2026-10-01 upstream merge

Merged upstream main while preserving dynamic textures, hidden cursors, modal
owner rollback and cross-window internal drag routing. The import-list conflict
in `crates/gpui/src/window.rs` keeps the dynamic texture types and adopts
upstream `InputPreference`. Upstream atlas texture lookup now returns `Option`;
a separate compatibility patch propagates a missing-texture error on DirectX
and Metal instead of assuming a released texture exists. The README review
marker is required by this repository's `.rules` for source changes.

Windows validation with the upstream-pinned Rust 1.98.1 toolchain:

```sh
cargo check -p gpui -p gpui_platform -p gpui_windows -p gpui_wgpu
cargo test -p gpui strided_update_preserves_pixels_outside_the_dirty_rectangle
cargo test -p gpui typed_drag_can_be_handed_to_another_window
cargo fmt -p gpui -p gpui_platform -p gpui_windows -p gpui_apple \
  -p gpui_linux -p gpui_web -p gpui_wgpu -- --check
```

All passed. Metal and Linux compilation require their platform CI jobs and
were not claimed as locally verified. MSVC emits proc-macro linker messages.


## 2026-10-06 deferred file drag API

Add transport-neutral VirtualFiles descriptors with cancellable, seekable content
providers. Resolution only advertises metadata; native adapters request bounded
64 KiB ranges on workers. Safe single Unicode names and case-fold duplicates are
validated before export. Add a can_drag gesture predicate to preserve modifier
selection, and an explicit virtual-file platform capability. macOS and Wayland
retain their local Files behavior and reject VirtualFiles until their native
adapters exist. The base remains 0544bd292a52fed9718e1ba9739c4ac82c41d223.

Windows validation: cargo check -p gpui -p gpui_windows; cargo test -p gpui
--features test-support virtual --lib (4 tests); existing Files promotion/re-entry
regression passed. No new filesystem/network dependency enters GPUI. macOS and
Linux compilation are not locally verified on this Windows host.


### Windows native file exports

Implement local CF_HDROP and deferred FILEDESCRIPTORW/FILECONTENTS exports using
IDataObject, IDataObjectAsyncCapability and seekable IStream. A dedicated OLE STA
runs DoDragDrop and pumps retained async consumers; a weak cancellation watcher
handles window destruction and five minutes of inactivity even during a blocked
Read. Active transfers have no total duration limit. Content remains unavailable
while hovering. Source-window markers restore typed GPUI drags without fake local
paths; a validated window message clears suspended drag state at native completion.
Each content open is independent; stream Release cancels its provider work.

Windows validation: cargo check -p gpui -p gpui_windows; cargo test -p gpui_windows
--features test-support external_drag_tests --lib (9 tests); package formatting
checks. Tests use a local mock provider and exercise Unicode/multiple/empty files,
bounded reads, EOF/short-source errors, seeks/clones, cancellation, window lifetime,
local CF_HDROP, hover probes and source markers. Manual Explorer/native desktop
drag is NOT verified. macOS promises and Linux remote staging remain unsupported.


## 2026-10-07 native drag input handoff

The dedicated drag STA did not inherit the initiating window thread's button or
foreground input state. Attach its message queue to the source queue for the
DoDragDrop gesture and restore the source keyboard snapshot after attachment
(which resets key state). Detach immediately after DoDragDrop; retained async
content streams do not keep input queues associated. Reconcile held keys on the
validated source completion event. Trace only the HRESULT/effect, never file
paths, contents or credentials. The test platform now advertises its already
implemented virtual-file drag support for application-level gesture regressions.

Validation on Windows: cargo check -p gpui -p gpui_windows; native export suite
10 tests including a real two-thread Win32 input-queue handoff and reattachment;
GPUI virtual-drag suite 4 tests; package formatting. NyaTerm adds visible file
previews and first-press row dragging in its own views. Manual Explorer gestures
still require user validation and are not claimed by this patch.


## 2026-10-07 virtual directory and native promise contracts

Add parent-before-child virtual tree descriptors with directory attributes and
worker-only lazy enumeration. Freeze the descriptor tree (including failures)
exactly once; cancellation never enumerates it. Add transport-neutral top-level
file promises and a capability query for receiver-supplied destinations. Tree
validation rejects traversal, missing/non-directory parents, duplicate paths,
unsafe Windows components, NULs and overlong descriptor paths before advertising.

Windows validation: GPUI virtual suite, 6 tests passed; package formatting and
cargo check -p gpui -p gpui_windows passed. Provider content remains deferred.


## 2026-10-07 Windows virtual directory export

Resolve lazy trees inside the OLE STA. Emit FILE_ATTRIBUTE_DIRECTORY for empty
and non-empty directories, preserving each file's original descriptor lindex.
Only ordinary files offer FILECONTENTS streams. Explorer owns destination naming
and final writes; no destination path is invented by this adapter.

Windows validation: 11 native export tests passed, including hierarchy attributes,
empty directories, reserved content indexes and deferred enumeration/opening.
Existing cancellation, asynchronous lifetime, input handoff, seek and clone tests
remain green. Native Explorer directory gestures still require manual validation.


## 2026-10-07 Finder file promises

Offer NSFilePromiseProvider items for files and directories. Retain the weak
promise delegate through userInfo, use a dedicated NSOperationQueue for writes,
and pass Finder's final file URL into the application provider. Complete exactly
once with an NSError on provider failure or panic. Delegate release cancels the
provider and no application Entity is retained. Local NSURL drags retain their
existing behavior. CI now compiles gpui_macos as well as the Metal renderer.

Formatting passed on Windows. Native macOS compilation is delegated to the branch
CI; Finder cancellation, collision naming and live SFTP drops require a macOS
manual check and are not claimed by this commit.


## 2026-10-07 Linux local URI drag export

Add X11 Xdnd copy-source negotiation, pointer/keyboard ownership, Escape/window
cancellation, URI selection delivery, directory/multi-file support and bounded
receiver lifetime on a separate X11 connection. Finish on the foreground queue
with the same GPUI drag-exit event used by Wayland. Wayland offers copy only so
remote staging paths cannot be moved out from under a reusable prepared export.
Both backends require completed local sources; direct-save protocols are not
advertised. Formatting passed; Linux compilation runs in branch CI. Live Nautilus,
Dolphin and compositor gestures need manual validation on those desktops.


## 2026-10-07 AppKit delegate ABI follow-up

The native macOS branch compile found that define_class delegate implementations
must omit Rust-only MainThreadMarker parameters and use method_id for retained
Objective-C return values. Correct both signatures and mark NSError construction
unsafe with its fixed-domain, no-userInfo contract. Windows formatting passes;
macOS compilation is rerun in branch CI. This is an ABI correction, not a change
to the promise destination or application data contracts.


## 2026-10-07 Xdnd completion ownership

Associate the foreground completion callback with its original cancellation
handle so an old receiver completion cannot clear a newer gesture or its window
cancellation. The preceding Linux branch CI compiled gpui_linux successfully;
this guard is formatted locally and the final revision is rechecked by CI.


## 2026-10-07 native promise dispatch regression

macOS, Linux and Windows branch checks passed for the corrected delegate revision.
Add a macOS-only Objective-C dispatch test for source retention, file/directory
names, operation queue ownership, exact destination URL propagation and one-shot
success/error completion. Its provider records destinations without writing files
or requiring Finder; branch CI runs this native ABI regression. Interactive Finder
and Linux file-manager gestures remain a distinct manual verification step.


## 2026-10-07 native drag lifecycle contract

Add optional typed Started/Dropped/Finished observers for flat and deferred
virtual payloads, with a pause query for native idle accounting. Existing payload
constructors and local URI sources retain their behavior. The contract describes
content provided to a consumer, not final filesystem persistence.

Validation: rustfmt and Windows consumer compilation passed in the subsequent
platform patch tests. Finder manual tests remain pending.


## 2026-10-07 Windows delivery completion and idle accounting

Emit typed lifecycle notifications once at async EndOperation or synchronous
consumer release. Preserve read failures, report drop acceptance separately, and
exclude active reads, deferred enumeration and user pauses from idle expiry.
Window destruction and explicit cancellation still wake providers.

Validation on Windows: `cargo test -p gpui_windows --features test-support
external_drag --lib` (13 passed). This includes seeks/clones, empty files/trees,
cancellation, one-shot completion and pause/active-operation idle accounting.
Explorer interactive multi-selection and final output hashes remain pending.


## 2026-10-07 shared macOS promise queue

All NSFilePromiseProvider delegates now return the same application-wide
NSOperationQueue with at most three concurrent operations, instead of allocating
one blocking queue per item. The existing completion callback still executes
exactly once per native request. The delegate dispatch test checks the new limit;
macOS CI compiles and executes it. Local URL dragging is unchanged.

Validation: rustfmt on Windows. macOS native compilation/test results must be
confirmed by branch CI; interactive Finder directory recovery remains pending.


## 2026-10-07 failed descriptor enumeration

Preserve a deferred enumeration error as a native delivery failure even when a
synchronous target releases without calling EndOperation. Validation: Windows
export suite (13 passed); the one-shot observer test uses real COM EndOperation
dispatch. Three-platform CI passed for preceding d24d377526, including the
macOS promise delegate ABI test: run 37620647522. Final revision is rechecked.

## 2026-10-13 upstream rebase

Upstream `main` is fixed at `26363aabdb31a0c016728634202e1ad5067033aa`.
Previous published NyaTerm head: `400d43cd62b6499c77a1400d6f83116d9845e187`.
The previous branch is retained locally as `backup/nyaterm-20261013`.

The effective old-base-to-fork tree (including merge-only resolutions) was
reconstructed byte-for-byte as separate concern commits before rebasing.
Old upstream merge history was flattened; no functional net change was discarded
except the explicitly documented upstream replacements below. The concern
commits and subsequent compatibility fixes remain separate.

| Concern | Reconstructed commit on old base |
| --- | --- |
| review marker | `523976eda98b3e1d1696e85569627d8ada2a45b8` |
| deferred file and directory contracts | `d16903cbe77c5fb1804511824e786f98fcccc87e` |
| mutable atlas textures | `112f62400a11b9fcab78ecfc26ae0a960377952e` |
| hidden cursor style | `e04b6595f4caf18ec789007e57f99d809cc1cc5c` |
| Linux native file export | `e024a2007680106a5d1d813c99d8e387ca5c4b3d` |
| macOS native file promises | `af445b011afb99913bd6df6d3033beaca36ebd36` |
| Windows native file export | `2eb1f0f1fecf4d6957aeebabcf5d9dd71a26e1d3` |
| cross-window internal drags | `52329da3ff97623cc0c30de145e32caeafd4e9d7` |
| modal owner rollback | `9de264438cb763ab7e8f46dd65cbee5a0357ecd7` |
| fork validation | `18c2aa08cd1b671a3aad026f9456a0b56ddbf578` |
| fork documentation | `39a6bb8e147c1928c1cc732c265191499a2ff768` |

Replay commits before this documentation update:

- `97f32191db57b090ea41c458846b56148c129117` docs(fork): preserve review marker
- `c8ba0d7c123213480e161c5ebb67324acf09a558` feat(fork): preserve deferred file and directory contracts
- `eaed18ac230bcd3edc086a0c60b0bc5049206659` feat(fork): preserve mutable atlas textures
- `53043f67c664609dd5fd30cd70443e679618098a` feat(fork): preserve hidden cursor style
- `d269194d72419fb4572acffaaa66443b266d1453` feat(fork): preserve Linux native file export
- `df878de2eeab2a3cc5415d63d387f323d096089a` feat(fork): preserve macOS native file promises
- `5c3ddf9322f44c861304f100e1e3f8fd17473752` feat(fork): preserve Windows native file export
- `d426f0f383462721b09a0272035a58dd7927d389` feat(fork): preserve cross-window internal drags
- `fd47c978b98e8e0d53acd385f88a396bd347012c` feat(fork): preserve modal owner rollback
- `748c0722a50db3004c15a5ffc50b78d0909fc418` ci(fork): preserve fork validation
- `cae68287b853719ed505ee3366b1a67e95679c67` docs(fork): preserve fork documentation
- `c2160fabe920c7c4e3206eee9b8f80a243e26a06` fix(gpui): adapt native drag patches to upstream platform changes
- `5db7a2ddeb4cdec0a2f772b20d922b8385b8f7ef` style(gpui): order combined virtual-file exports

Retained dynamic textures, hidden cursors, modal owner rollback, cross-window
typed drags, deferred file/directory contracts, native Windows exports, AppKit
file promises and Linux Xdnd export with the previous lifecycle limits.
Upstream now assigns WM_USER+10 to display changes, so native-drag completion
moves to WM_USER+11. Upstream DisplayId/TestDisplay imports stay present; obsolete
end-session/X11 destroyed state is not resurrected. The only additional style
change orders the combined GPUI public imports.

Windows checks for GPUI, platform, Windows and WGPU passed; strided dirty-region
upload (1), virtual contract suite (6), cross-window handoff (1), and native
external drag suite (13) passed. Scoped fmt for all eight modified GPUI/platform
packages passed. Branch CI retains native macOS promises and Linux backend checks.


## 2026-10-14 interrupted pointer gestures

Add `PointerCancelEvent`, `PointerCancelReason::{CaptureLost, CancelMode}` and
`PlatformInput::PointerCancelled` to the window input listeners. Cancellation
clears GPUI's drag, preview, hitbox capture and pending element clicks before
notifying application listeners, without synthesizing mouse-up or accepting a
drop. `App::has_internal_drag()` excludes native file drag ownership so consumers
can handle Esc without interfering with OLE export.

Windows classifies capture release as normal mouse-up, native drag handoff or
explicit cancellation. Unexpected WM_CAPTURECHANGED/WM_CANCELMODE notifications
are posted after the native callback with a window validation value and a gesture
generation shared by the platform's windows. Duplicates and old notifications
cannot cancel a later gesture, including one started in another window. A new
mouse press clears the previous internal drag if its deferred cancellation has
not yet arrived. WM_CANCELMODE still reaches DefWindowProc for native cleanup.

Windows validation: GPUI drag lifecycle suite (9 passed), native pointer
cancellation state tests (5 passed), and gpui_windows/gpui_platform check passed.
The full Windows native suite passed 42 tests (one subprocess fixture ignored
by the harness and exercised by its parent); scoped gpui/gpui_windows fmt passed.
Branch CI now covers safe HWND queries, cancellation and GPUI drag lifecycle
alongside the existing native file export suite. Interactive external application
dragging, mixed DPI and live remote exports remain pending manual verification.

## 2026-10-14 cancellation wins over queued button-up

Reject a mouse-up whose gesture already has a pending unexpected capture
cancellation. Windows can have queued the button-up before the posted cancel
notification, so treating it as an ordinary release would accept a drop or
detach a tab that was already cancelled. Preserve the queued notification and
its generation instead; ordinary releases and OLE handoff remain unchanged.

Windows validation: pointer cancellation suite (6 passed), gpui_windows check
and scoped fmt passed. The added state regression preserves the once-only
notification through the late-up release path.

Validation is on Windows; native macOS/Linux checks are delegated to the
branch workflow. Interactive GUI/file-drop and real-server authentication
checks were not performed by this update. Their outcomes must not be inferred
from scripted peers or compile checks.

## 2026-10-15 timed test shutdown and real worker completions

Read the test timeout tick budget before locking the scheduler RNG. Previously
`block_until` locked the RNG and then scheduler state, while a real worker waking
a foreground or background task locked state and then the RNG. GPUI test app
shutdown could deadlock with a storage completion after windows were released.
The change keeps random choices and timeout budgets intact and removes the
opposing nested lock acquisition.

Windows validation: all 30 scheduler tests passed, including a bounded regression
with 10,000 timed waits completed by a real worker. Scoped scheduler formatting
passed. The branch workflow now runs scheduler tests on macOS and Windows.
Native macOS validation remains pending CI.

## 2026-10-17 bounded dynamic texture staging

Borrow packed dynamic texture pixels and allocate padded row staging fallibly
without cloning the complete frame. WGPU retains one upload buffer until submit,
so make that copy and the pending-upload reservation fallible and roll back
atlas allocations on failure.

Windows validation: GPUI dynamic_texture tests (4 passed), WGPU swizzle tests
(2 passed), including packed borrowing, padded extraction and overflow checks.
Native GPU exhaustion and macOS/Linux execution remain unverified.

## 2026-10-17 native atlas allocation errors

Metal atlas allocation checks newTextureWithDescriptor for nil before creating
an owned texture wrapper. Native WGPU atlas allocation captures memory,
validation and internal errors in device scopes; it polls their synchronous
native results once, returning failure without blocking the UI. A deferred
result is conservatively rejected. Browser WGPU behavior is unchanged.

Windows validation: cargo test -p gpui_wgpu --lib wgpu_atlas::tests --offline
passed all six tests, including an invalid native extent followed by a healthy
allocation. The existing four dynamic_texture tests also pass. Metal changes
were inspected only; macOS runtime validation remains required. DirectX
CreateTexture2D already returns allocation errors; DirectX/Metal uploads borrow
the input slice, while WGPU retains one fallible copy until frame submission.

## 2026-10-18 Windows modal owner restoration before hide

Restore a modal GPUI window's disabled owner before hiding it, while the dialog
still has foreground activation. The deferred Drop path still waits for active
native prompts to finish. Accepted WM_CLOSE requests use the same one-shot
restoration; rejected requests leave modality intact. WM_DESTROY only re-enables
an unreleased owner, without requesting foreground activation. Re-check the
foreground after EnableWindow so background closes cannot steal another app's
focus. Owner selection remains GetActiveWindow; no public API changes.

Debug diagnostics contain only HWNDs, lifecycle stages and validity/enabled/
activation results. Failed owner enabling or foreground restoration is warned;
no titles, input, credentials or connection data are logged.

Windows validation: `cargo test -p gpui_windows --features test-support --
--test-threads=1` passed (49 tests; one subprocess fixture ignored by the parent
harness). Six new native-window tests cover enable-before-hide (observed at
WM_SHOWWINDOW after pumping ShowWindowAsync), one-shot restoration, rejected
close, destroyed/missing owners, background close and owner/child/sibling routing.
Existing native-dialog serialization/cancellation tests also pass.

`cargo check -p gpui -p gpui_windows -p gpui_platform` and
`cargo fmt -p gpui_windows -- --check` also passed on Windows.

## 2026-10-20 upstream rebase

Fixed upstream main: `042e0406d33cfb312ea7e5796870671e0afa7383`.
Previous published head: `77a6246ddff9cafa6a72380fee60feedaa89b7d2`.
The original branch is retained locally as `backup/nyaterm-20261020`.

Replay every maintained concern separately, including mutable textures and
fallible staging/atlas allocation, hidden cursors, deferred cross-platform file
exports, safe internal drag targets, pointer cancellation and late-release
rejection, modal-owner restoration, and the timed scheduler lock fix.
Retain upstream WindowInsets in the combined window imports. Upstream's WGPU
30 git revision and new atlas sprite grouping are retained; no local feature is
removed or replaced in this rebase. Original and final patches and range-diff
are retained in the external synchronization audit directory.

Windows validation with pinned Rust 1.98.1 passed:
- GPUI, platform, Windows and WGPU cargo checks;
- four dynamic-texture, six virtual-file and nine drag lifecycle tests;
- 49 native Windows tests (one subprocess fixture ignored by the harness and
  exercised by its parent), including modal owners and pointer cancellation;
- six WGPU atlas tests, including a failed native allocation followed by success;
- all 30 scheduler tests, including real-worker timed completion;
- formatting for all eight affected GPUI/platform packages.

The scoped script/clippy result and native platform workflow outcomes are
recorded by the consuming NyaTerm synchronization report. Interactive native
file dragging, mixed DPI, modal activation and live remote export are not
claimed as tested by these automated checks. macOS/Linux native compilation
and execution require the branch's platform jobs.

The scoped strict lint script initially found that the fork's mock TestAtlas
and its state were compiled outside unit tests and were unused with downstream
test-support. Move the mock and its imports into dynamic_texture_tests instead
of suppressing dead-code diagnostics; production code and public APIs are
unchanged. The dirty-region regression is rerun after this test-only move.

The final `script/clippy -p gpui_windows -p gpui_wgpu` passed its release,
all-target, all-feature and deny-warning checks. Remove three redundant clones
in native export fixtures and explicitly expect the UI-thread spawn prohibition
only on the synchronous foreign-process unit-test fixture. The final four
texture regressions and 49 native Windows tests passed again. These changes
only affect test helpers and preserve the runtime patch series.

### Overlay HWND reentrancy lifetime

The overlay window procedure retains its context across forwarded input and
activation, which can synchronously destroy the window. WM_NCDESTROY invalidates
the HWND; a separate attachment marker balances the creation reference even when
CreateWindowEx fails after WM_NCCREATE. An owner-destruction regression test uses
hidden Win32 windows without a remote server.

Windows validation: `cargo test -p gpui_windows --lib --features gpui/test-support
owner_destruction_invalidates --target-dir E:/Projects/Rust/nyaterm/target` passed
(1 test). `rustfmt --edition 2024 crates/gpui_windows/src/native_overlay.rs` and
`git diff --check` passed. Real RDP/IME and ARM64 hardware acceptance remain pending.

## 2026-11-06 accessibility rollback for prepaint retries

An accessible virtual list can prepaint its children twice in one frame when a
child requests autoscroll. `Window::transact` discarded hitboxes and dispatch
nodes from the aborted pass, but retained its accessibility nodes, causing
`Duplicate a11y node id` panics in debug builds and missing nodes in release.
NyaTerm's AI-history disclosure controls reproduced this with distinct IDs.

Checkpoint accessibility state alongside the existing prepaint state. Restore
open ancestors, their child references and metadata, focus and active descendant,
focus mappings, node bounds and append-only action-listener lengths on failure.
Remove aborted real and synthetic node IDs and debug provenance before retry.
Completed nodes are not copied; inactive accessibility skips node-stack copies.
Nested transactions and the real-duplicate assertion retain their semantics.
No public API or persisted-data changes.

Linux validation in the reduced fork workspace:
- `cargo test -p gpui --lib -- --test-threads=1`: 453 passed, two ignored,
  including six checkpoint tests and an up/down autoscroll regression that
  verifies final node bounds, parent references and focused-node publication.
- `cargo fmt -p gpui -- --check` and `git diff --check` passed.
- `cargo clippy -p gpui --lib --tests -- -A clippy::approx_constant
  -A clippy::redundant_clone` passed. Unmodified upstream code blocks the
  default command on Rust 1.99: the approximate golden ratio in `geometry.rs`
  and a redundant clone in an existing `window.rs` pointer-cancellation test.
  Both exceptions are limited to validation command flags, not source changes.
- The consuming NyaTerm disclosure regression fails on the old pinned revision
  with the same duplicate-node panic; it also tests mouse and keyboard activation
  after retry when consuming the fix.

Windows native execution and the original complete AI-history scenario have not
been tested in this Linux environment. The Linux adapter's existing unused
`wl_pointer` warning is unrelated to this change.


## Planar video textures — 2026-11-15

Adds bounded, reusable I420 video texture APIs, source color matrix/range and
backend capability discovery. Three tightly uploaded planes share an R8 atlas
allocation so existing sprite clipping, opacity and scene ordering remain
consistent. Each plane clamps sampling to its own texel centers. BGRA dynamic
textures retain their API. Headless/unsupported backends report no capability.

Validation of the complete patch series: consuming NyaTerm `cargo check -p
nyaterm-app` passed on Windows/MSVC with the local fork override; native DirectX
pixel readback covers limited/full range, BT.709 red, opacity and clipping.
WGSL storage/WebGL validation and record-size checks pass. Metal runtime and
Linux device execution remain pending; no hardware decoding is introduced.

Windows backend patch: DirectX R8 plane uploads and explicit YUV shader sampling.
`cargo test -p gpui_windows --features test-support --lib planar_video_tests`
passed (1 native GPU test); vertex/pixel entry points also compiled with
D3DCompile. The test uses an invisible native window and synthetic colors only.

Metal backend patch: R8 video updates, capability reporting and the matching
BT.601/709/2020-NCL shader path. Shader record fields are generated from the
shared Rust definition by the existing cbindgen build. Static API/layout review
completed; macOS compilation and native GPU acceptance require a macOS runner.

wgpu backend patch: R8 video uploads and WGSL conversion, including the WebGL
record reader. `cargo test -p gpui_wgpu --lib shader` passed all four tests on
Windows: storage/WebGL/subpixel shader validation and CPU/shader record sizes.
Linux native rendering remains an outstanding platform acceptance item.


## Windows deferred file clipboard — 2026-11-17

Expose a repeatable file clipboard provider and platform clipboard revision.
Windows publishes copy-only OLE data on its own STA and reuses bounded virtual
file streams. Format probes do not enumerate remote trees. Each paste has an
independent delivery session; replacing the clipboard retains active streams
until release (with the existing idle timeout). Ordinary clipboard APIs and
existing native drag sources retain their behavior. Non-Windows platforms
report unsupported for the new publication API.

Validation: consuming NyaTerm with the local fork override on Windows/MSVC:
`cargo test -p gpui_windows --lib external_drag_tests` passed 15 tests, including
new repeated-paste and metadata-only directory-probe regressions. The NyaTerm
integration compiled with `cargo check -p nyaterm-desktop --tests` before the
final UI integration pass. Explorer end-to-end paste with a live SFTP source
has not been performed; remote-source acceptance remains required.


Clipboard ownership follow-up: reject new GetData requests after replacement,
while existing content streams keep the STA alive independently of the current
data-object generation. Count live streams explicitly rather than inferring
ownership from Arc counts. Validation: all 16 Windows external_drag_tests passed,
including replacement during an open stream; existing drag tests remain green.

## 2026-11-19 owned dynamic texture uploads

Add owned packed BGRA insertion and validated dynamic-texture batch updates.
Native synchronous atlases borrow the owner for the call. WGPU retains the
original BGRA allocation until submission/removal and takes one atlas lock
per batch; RGBA-only formats retain the swizzle fallback. Validate every
update before dispatch so malformed batches cannot submit a valid prefix.
Existing borrowed APIs and shared dynamic-texture identity remain compatible.

Linux, Rust 1.99.1: GPUI tests in a scoped source-copy validation workspace
passed (484 passed, two ignored); WGPU library tests passed (49). Tests cover
owner identity/lifetime, removal before upload and invalid-batch atomicity.
NyaTerm desktop and native-probe compilation passed with local fork patches.
Touched-file rustfmt and git diff --check passed. Native X11 rendered the
probe, but pixel readback is unavailable in the baseline Linux window backend.
Windows/Metal and physical display latency are unverified.

## 2026-11-19 Linux window readback for native probes

Forward test-support through gpui_platform to the Linux and WGPU crates. Add
X11/Wayland window readback using the existing window renderer core, atlas
and pipelines; reuse the bounded padded-row GPU copy routine with headless
rendering. The readback path is test-support-only and does not run in normal
application rendering.

Linux, Rust 1.99.1: all 49 WGPU library tests pass after the shared readback
refactor. NyaTerm native X11 1080p and 4K full-frame owned/borrowed probes
passed BGRA channel-order readback on Mesa llvmpipe; 1080p column uploads
preserved surrounding pixels. This software adapter is not hardware GPU or
physical-display acceptance. Wayland runtime, Windows and Metal remain pending.

## 2026-11-19 owned-upload regression jobs

Add WGPU owned-buffer lifetime/batch checks on Linux and the shared owned
texture validation test on Linux, Windows and macOS to the branch workflow.
Local scoped Linux validation additionally passed all 54 gpui_linux tests,
WGPU lib/test clippy, and all eight X11 1080p/4K full/column owned/borrowed
readback fixtures on Mesa llvmpipe. GPUI lib tests earlier passed 484 with
two ignored; WGPU tests passed 49 after readback factoring. Hosted/native
Windows/Metal, Wayland presentation and hardware GPUs remain unverified.

## 2026-11-23 atlas benchmark video metadata

Initialize the four video metadata fields in the BGRA atlas benchmark's
PolychromeSprite fixture. The earlier planar-video change added these required
fields but left this all-targets benchmark initializer behind. Zero selects the
existing BGRA path. Validation: scoped Linux script/clippy with gpui_platform
and gpui_linux, all targets and features.

## 2026-11-23 native relative pointer locking

Expose Window::set_pointer_lock/is_pointer_locked and PointerLockEvent without
changing bounded mouse coordinates. Windows owns a raw-input registration and
cursor constraint and restores only resources still owned by that window. X11
uses XI2 raw motion/device grabs and restores its event-mask contribution.
Wayland uses one-shot pointer constraints plus relative pointers, rejects stale
proxies and cancels on focus, seat or capability loss. macOS pairs Quartz cursor
disassociation/hiding with restoration on release, loss of key status and drop.
Setters never synchronously invoke input callbacks. Acquisition is explicit;
compositor revocation does not silently reacquire. TestWindow models ownership
and deactivation for downstream lifecycle tests. Other backends reject acquisition.

The gpui_platform pointer_lock example is a native acceptance probe: click its
window to capture, Shift+F12 to release, and it exits after 30 seconds (optional
first argument changes the timeout). It reports synthetic motion counters only.
A modifier-only Ctrl+Alt chord is avoided because it can represent AltGr.

Validation (Rust 1.99.1): scoped Linux GPUI library tests 484 passed/2 ignored;
Linux platform tests 55 passed; Windows raw-mouse unit test passed. Native X11
Xvfb/Openbox at 800x600 delivered 50 raw events totaling X=5000/Y=2000 with two
acquisitions and both shortcut/focus-loss releases. Linux script/clippy passed
for gpui_linux and gpui_platform, all targets/features; Windows script/clippy.ps1
passed for gpui_windows. Downstream NyaTerm Windows check, 66 remote-desktop tests
and two fractional-motion accumulator tests passed. The macOS x64 cross-target
Rust check passed with a check-only shader include to bypass the host-gated Metal
build script; no native Apple build or rendering validation is claimed. Its
existing hidden-cursor Objective-C macro emits a pre-existing syntax warning.
Physical Windows/macOS pointer behavior and real Wayland compositors remain
manual acceptance requirements. The native API does not capture system shortcuts.

## 2026-11-28 X11 XIM lifecycle and caret recovery

Replace one-shot XIM initialization and per-FocusIn context creation with a
recoverable connection and per-window contexts. Create contexts only after the
handshake, serialize management requests, balance focus notifications, destroy
retired contexts, and reject stale/unfocused callbacks. Handshakes and pending
requests time out after five seconds. Retry at 500ms/1s/2s/5s while an input is
focused; stop maintenance when idle and remove its timer on connection teardown.
Never replay a key whose send may already have reached the server.

Select an advertised preedit style with passive status. Prefer callbacks, then
server-rendered position/root styles: default fcitx5 does not advertise callbacks
unless UseOnTheSpot is enabled. Reply to PreeditStart and apply Unicode preedit
updates by character. Use the input handler's stable focus ID to reset composition
when fields change, without changing other platform backends.

Cache/coalesce per-window spot coordinates and resend after context creation or
focus recovery. Position updates only change SpotLocation, preserve signed
coordinates, and use the owning window's scale. Rendering adapters schedule XIM
work on the event loop; callbacks run outside state borrows. The xim-rs dependency
moves to nyakang/xim-rs `nyaterm` at d422786a20d3da13e610ca8faec6b518dc008f5f,
which releases its private communication window on failure/drop and exposes the
transport contract for deterministic tests. NyaTerm issues: #1017, #1073, #1156.

Validation: Linux scoped source-copy workspace, GPUI Linux library tests and
`script/clippy` for gpui_linux/gpui_platform, all targets/features, pass. The native
probe passed under isolated D-Bus/Xvfb/Openbox with fcitx5 5.1.19 (default and
UseOnTheSpot) and IBus 1.5.34-rc2/Rime 1.6.0. Each mode passed 100 focus switches,
server restart without app restart, and 60 seconds of continuous Chinese input;
late server startup passed for default fcitx5 and IBus. Both fcitx modes verified
candidate positions at two caret locations. This is X11 software-display evidence,
not native KDE/GNOME or physical Windows/macOS/Wayland acceptance.

The `gpui_platform` example `xim_input` and `script/test-xim.py` provide the native
fixture. Build with `cargo build -p gpui_platform --example xim_input --features x11`;
run the script with `--probe <binary> --engine fcitx|ibus --output <directory>`.
`--late-start` checks discovery/retry, and `--on-the-spot` exercises fcitx callback
preedit. Install the Rime luna_pinyin schema data as well as ibus-rime. The script
owns a private display and D-Bus, redirects XDG directories, and reports only
synthetic-input counters/protocol metadata. CI also runs the deterministic XIM
state tests. Actual NyaTerm terminal/search-field integration is validated in the
consuming application's change.
