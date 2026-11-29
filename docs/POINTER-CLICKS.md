# VR pointer clicks: reliable single and double clicks in Linux apps

Working as of 2026-11-29 on the PICO 4 Frame Shell, with Dolphin running as a
WayVR window (no PC stream).

## Symptoms

- Double-clicking a folder or file in Dolphin usually selected it once. Opening
  it took several attempts.
- A single click on a Dolphin Places bookmark sometimes only highlighted the
  folder instead of opening it.
- Holding the trigger for a moment could start a drag instead of a click.

## Cause

The ray position is not perfectly still: tracking and hand tremor move it by a
few pixels from frame to frame. The trigger path sent each click as:

1. a pointer motion to the ray's hit position, then the button press;
2. later, a pointer motion to the ray's *current* position, then the button
   release.

If the ray drifted while the trigger was down (or after the 300 ms click freeze
ended), the application received press → move → release and Qt/GTK treated that
as a small drag, so no click was emitted. A drag also explains the Places item
that only got selected.

Between two clicks nothing held the pointer still either. The second press was
sent at the jittered ray position, often more than Qt's `startDragDistance`
(10 px) from the first press, so the second click was treated as a fresh single
click and the double click never happened.

## Fix

`WvrServerState` in `wayvr/wayvr/src/backend/wayvr/mod.rs` now keeps a
**click anchor**:

- On a press the click position is stored, and the release is sent at that same
  point instead of wherever the ray has drifted to.
- A second press within `CLICK_DEADZONE_PX` (20 px) of the stored anchor uses
  the anchor's exact coordinates. Both presses of a double click are therefore
  at the same pixel, whatever the ray did in between.
- While the trigger is down, `send_mouse_move` sends no motion inside the
  deadzone; beyond it, motion is held until the existing
  `click_freeze_time_ms` window ends, and only then does a drag start. A
  deliberate move still clears the anchor, so drag and drop keeps working.
- The anchor is dropped when the pointer moves to another window, when a drag
  starts, and on a drag-and-drop release.

The screen-overlay path (local or streamed PC monitors) uses the same idea
through `Cursors` in `wayvr/wayvr/src/backend/input.rs`:

- `click_press` / `click_release` store and return the anchor; a press within
  the deadzone reuses the previous click's point.
- `hover` suppresses motion inside the deadzone and during the click freeze.
- `screen_pointer` now moves to the click point *before* pressing (previously
  the button went down first) and moves back to the anchor before releasing.
  `DesktopOverlay` scales the 20 px deadzone into the overlay's normalized
  coordinates.

The click freeze setting (`click_freeze_time_ms`, default 300 ms) is unchanged;
it limits how long a press is fully frozen before it can become a drag.

## Files

- `wayvr/wayvr/src/backend/wayvr/mod.rs`: `ClickAnchor`, `click_holds`,
  anchored `send_mouse_button`, motion suppression in `send_mouse_move`.
- `wayvr/wayvr/src/backend/input.rs`: `Cursors::click_press` /
  `click_release`, `CLICK_DEADZONE_PX`, hover deadzone, unit tests.
- `wayvr/wayvr/src/overlays/screen/backend.rs`: anchored screen pointer, press
  after the move.
- `wayvr/wayvr/src/frame_shell/desktops.rs`: normalized deadzone for PC
  monitor overlays.

## Build and deploy

`libwayvr.so` is built in the headset chroot:

```sh
chroot /data/var/tmp/pico4-build/host /bin/bash -lc \
  'cd /work/wayvr && cargo build --locked --release -p wayvr --lib \
   --no-default-features --features openxr,wayland,feat-monado-metrics'
install -o steamos -g steamos -m 755 \
  /data/var/tmp/pico4-build/host/work/wayvr/target/release/libwayvr.so \
  /home/steamos/.local/share/frame-shell/lib/libwayvr.so
systemctl --user restart frame-shell.service
```

## Verification

- Unit tests: `cargo test -p wayvr --lib ... backend::input::tests` — the three
  anchor tests pass.
- Temporary debug logging showed every release at exactly its press
  coordinates (`WayVR click release ... (anchored)`) and the second press of
  each double click marked `(anchored)` at the first click's point, even when
  the ray had moved between them.
- On the headset, double-clicking folders in Dolphin opens them, Places
  bookmarks open on one click, and dragging files still works.
- The debug logging and its temporary systemd drop-in were removed, and the
  deployed library was rebuilt from the clean source.

## Rollback

- Library: restore `libwayvr.so.pre-clickfix` and restart
  `frame-shell.service`.
- Source: revert the click-anchor commit under `frame-shell`; it changes no
  persisted state.
