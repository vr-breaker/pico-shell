# Floor height and Beat Saber player height

State as of 2026-11-29 on the PICO 4 Frame Shell.

## What is where

| Piece | Path |
| --- | --- |
| Frame Shell library (dashboard, floor controls) | `~/.local/share/frame-shell/lib/libwayvr.so` |
| Previous library (before floor menu) | `~/.local/share/frame-shell/lib/libwayvr.so.pre-floor-menu` |
| Floor CLI | `/data/frame-shell/bin/frame-floor` |
| Floor mesh producer | `/data/frame-shell/bin/frame-floor-estimate` |
| Producer unit | `~/.config/systemd/user/frame-floor-estimate.service` |
| WayVR playspace save | `~/.config/wayvr/playspace.json5` |
| WayVR general config | `~/.config/wayvr/conf.d/zz-saved-config.json5` |
| Beat Saber settings (adapter) | `lepton-app/../settings.conf` and external `framebridge.conf` |
| Beat Saber APK with `floor_offset` adapter | `lepton-app/game.apk` (backup `game.apk.pre-floor`) |
| Native WayVR build catalog | `/data/var/tmp/pico4-build/host` |

## How the floor works

- WayVR's **Floor / playspace** menu has:
  - **Fix floor (10 seconds)** - collects room-mesh estimates for 10 s, averages
    them and sets the Monado STAGE floor; use while wearing the headset and
    looking at a clear floor.
  - **-1 cm / +1 cm** - step the current STAGE floor immediately.
  - **Auto** - take one fresh mesh estimate and apply it immediately.
- `frame-floor-estimate` watches `$XDG_RUNTIME_DIR/monado-floor-wanted`, asks
  `pico4-slamd` for depth meshes through `/dev/shm/pico4-slam`, finds the
  dominant horizontal plane near the head and writes
  `$XDG_RUNTIME_DIR/monado-floor` (height + support + points).
- `frame-floor` applies the STAGE offset through libmonado and saves
  `openxr_space_center` in `playspace.json5`.
- `floor_calibration_on_start` is **false**, so restarting the shell does not
  calibrate a floor from a headset left on a table.

## Beat Saber height

Beat Saber uses OpenXR floor-level tracking (`LOCAL_FLOOR`) and forces
`automaticPlayerHeight=true`; it overwrites a hand-edited `PlayerData.dat`.
The per-game FramePort adapter setting is therefore the usable control:

    floor_offset=1.575

in `settings.conf` and the external `framebridge.conf`. With the current
STAGE floor (`-0.593 m`) this made Beat Saber report `playerHeight 1.8044` for
a 1.84 m player at ~90 fps. If the STAGE floor is moved again, add/subtract the
same amount to/from `floor_offset`; the adapter is per game and does not move
the shell/PC floor.

## Rebuilding WayVR on the headset

The headset has its own aarch64 build catalog (Rust 1.99, all native dev
packages) at `/data/var/tmp/pico4-build/host`; its source is `/work/wayvr`.

    h=/data/var/tmp/pico4-build/host
    for m in proc dev sys; do mountpoint -q "$h/$m" || mount --bind "/$m" "$h/$m"; done
    chroot "$h" /bin/bash -lc '
      export PATH=/opt/cargo/bin:$PATH CARGO_HOME=/opt/cargo RUSTUP_HOME=/opt/rustup
      cd /work/wayvr
      cargo build --locked --release -p wayvr --lib \
        --no-default-features --features openxr,wayland,feat-monado-metrics'
    # /work/wayvr/target/release/libwayvr.so

Install with owner `steamos`, mode 755, then restart `frame-shell` from the
user session. The previous library is `libwayvr.so.pre-floor-menu`.

## Beat Saber APK adapter

The FramePort OpenXR adapter (`native/adapter/frame_adapter.c`) has the
`floor_offset` setting. Rebuild with `python3 native/build.py --only adapter`
and replace `lib/arm64-v8a/libopenxr_loader_generic.so` in the modded APK;
re-sign v2. The deployed APK backup is `game.apk.pre-floor`.

## Rollback

- Floor UI: restore `libwayvr.so.pre-floor-menu`, restart the shell.
- Beat Saber height: set `floor_offset` back to the previous value in
  `settings.conf`, relaunch the game.
- APK adapter: restore `game.apk.pre-floor`, relaunch.
- Floor producer: disable/remove `frame-floor-estimate.service` and the two
  scripts if the feature is not wanted.
