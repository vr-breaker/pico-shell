# Floor height and Beat Saber player height

Working state as of 2026-11-29 13:35 on the PICO 4 Frame Shell. Beat Saber
reports the correct player height for the 1.84 m player and runs at 90 fps.

## Final working setup

| Piece | Value / path |
| --- | --- |
| Monado STAGE floor Y | **`-0.822 m`** (current relocalised room; see "one rule") |
| PICO tracker floor, same feed | **`-0.822 m`** |
| Beat Saber adapter `floor_offset` | **`0.0`** |
| Game head Y (`xrLocateViews`) | `1.644 m` at the check, game running 90.2 fps |
| `floor_calibration_on_start` | `false` |
| Frame Shell source | `c0fa8bb` on top of `f04c94b` |
| Deployed library | `~/.local/share/frame-shell/lib/libwayvr.so` (built from `c0fa8bb`) |
| Floor CLI | `/data/frame-shell/bin/frame-floor` |
| Floor producer | `/data/frame-shell/bin/frame-floor-estimate` |
| Producer unit | `~/.config/systemd/user/frame-floor-estimate.service` |
| WayVR playspace save | `~/.config/wayvr/playspace.json5` |
| WayVR general config | `~/.config/wayvr/conf.d/zz-saved-config.json5` |
| Beat Saber settings | `lepton-app/../settings.conf` and external `framebridge.conf` |
| Beat Saber APK with the adapter | `lepton-app/game.apk` |

The Stage Y is *not* a constant. It is whatever PICO reports as the physical
floor in the current tracking origin; it moved from `-0.046` to `-0.822` when
the room relocalised during the session. The height stayed correct because the
Stage followed the PICO floor.

## The one rule

**Stage floor Y must equal PICO's tracker floor for the current room, and the
Beat Saber adapter must stay `0.0`.**

The game's floor-level space puts the head at

    game head Y ≈ HMD root Y - Stage Y - floor_offset

so a Stage that is too high by `d` makes the game's height too low by `d`
(and the reverse). PICO's tracker floor `F` is exactly the Stage value that
makes `game head Y` the real eye height. Measured examples:

| STAGE | adapter | game head | Beat Saber height | Why |
| --- | --- | --- | --- | --- |
| `-1.388` | `1.575` | `1.395` | 1.5 m | mesh floor, adapter from the old origin |
| `-0.333` | `0.0` | `1.929` | 2.1 m | controller floor, 29 cm too high |
| `-0.046` | `0.0` | `1.644` | correct | PICO floor before relocalisation |
| `-0.822` | `0.0` | correct | correct | PICO floor after relocalisation |

The old success pair **`-0.593` + `1.575`** matched an older PICO tracking
origin. Once PICO relocalises, both the HMD root and its floor shift by the
same amount, so the height stays right only while `Stage = PICO floor`. The
adapter is a per-game constant and cannot track relocalisation; that is why it
is back at `0.0`.

## How the floor is produced

    PICO OS ground detection
      -> /dev/shm/pico4-slam   (floor_status, floor_height, room_t, cloud)
      -> frame-floor-estimate  (user service)
      -> $XDG_RUNTIME_DIR/monado-floor
      -> WayVR floor_estimate.rs -> STAGE offset + playspace.json5
      -> Monado STAGE -> Beat Saber LOCAL_FLOOR + shell floor grid

`frame-floor-estimate` reads the PICO tracker's own ground detection instead of
guessing a plane from the depth mesh:

    height = 1.6 - floor_height + room_t[0]        (1.6 m = Monado PICO origin)

It writes `1 <timestamp_ns> <height_m> <support>` plus up to 1024 points of
PICO's see-through depth cloud (drawn as the calibration samples). Until a new
detection arrives the old estimate is withdrawn, so a fix never applies stale
data. The producer is the `89de061` version of the script.

`frame-floor` writes `STAGE` through `libmonado`
(`mnd_root_set_reference_space_offset`) and saves the same Y in
`playspace.json5` (`openxr_space_center[10]`), so it survives a shell restart.
After a floor change the shell recreates its OpenXR `STAGE` space
(`app.stage_space_dirty` in `state.rs` / `mod.rs`), which makes the floor grid
follow the new floor.

## Floor menu and CLI

The dashboard **Floor / playspace** menu, in the working build:

- **Fix floor (10 seconds)** - `FrontendTask::DetectFloor`: 10 s of PICO floor
  samples, averaged, applied to STAGE. The hint text still says "Look toward
  clear floor while collecting" (cosmetic leftover from the mesh version).
- **-1 cm / +1 cm** - `frame-floor down|up`, step the STAGE floor.
- **Auto** - `frame-floor auto`, one fresh PICO floor estimate applied at once.
- **Show floor debug visualization** - draws the grid and the PICO cloud.

    frame-floor status              # STAGE Y + producer estimate + age
    frame-floor auto                # apply a fresh PICO floor
    frame-floor up [m] / down [m]   # step the STAGE floor (default 1 cm)
    frame-floor set <m>             # absolute STAGE Y

Deliberately **not** wired to the menu any more:

- `DashPlayspaceTask::FixFloor` (controller-on-floor calibration,
  orientation-aware offset). It set STAGE `-0.333 m` and the game showed 2.1 m.
- the mesh-plane `Auto` of `f04c94b`. It set STAGE `-1.388 m` / `-0.601 m` and
  the game showed 1.5 m / 2.5-3 m.
- the controller floor button was removed from `playspace_menu.xml`.

## Diagnostics

    # Stage floor + producer value
    frame-floor status
    # raw HMD/controller poses in the shell frame
    ~/.local/share/frame-shell/bin/wayvrctl input-state
    # what the game actually sees
    grep -a "xrLocateViews\|floor_offset" \
      ~/Applications/quest-frame/com.beatgames.beatsaber/launch.log | tail
    # pacing / fps
    grep -a "pacing:" .../launch.log | tail -3
    # calibration log
    journalctl --user -u frame-shell | grep -a "Floor calibration\|Stage Y"
    journalctl --user -u frame-floor-estimate | tail

Expected with the headset worn and standing: `xrLocateViews` head Y around
1.6-1.7 m for the 1.84 m player (Beat Saber's `playerHeight` is roughly 0.1 m
more), `floor_offset: ... by 0.000 m` never appears (the adapter is silent at
0), pacing 90 fps.

Reading the PICO feed directly (`room_t` is the relocalisation shift; the
formulas are in the producer header):

    python3 - <<'PY'
    import mmap, struct, time
    m = mmap.mmap(open("/dev/shm/pico4-slam", "r+b").fileno(), 0)
    gen = struct.unpack_from("<I", m, 12)[0]
    rs, rg = struct.unpack_from("<II", m, 48)
    rt = struct.unpack_from("<3d", m, 64)
    n = struct.unpack_from("<Q", m, 32)[0]
    p = 327872 + ((n - 1) % 4096) * 136
    ts = struct.unpack_from("<q", m, p)[0]
    pos = struct.unpack_from("<3d", m, p + 8)
    fh = struct.unpack_from("<d", m, p + 128)[0]
    up = rt[0] if rs == 1 and rg == gen else 0.0
    print("head root", round(1.6 + pos[0] + up, 3))
    print("pico floor", round(1.6 - fh + up, 3))
    print("age", round((time.clock_gettime_ns(time.CLOCK_MONOTONIC) - ts) / 1e9, 2))
    PY

## Pitfalls

- **A fix taken while the room relocalises can land wrong.** Observed during the
  session: `0.468 m` and `0.045 m` estimates saved in a row before the tracker
  settled at `-0.822 m`. The last applied value wins; press **Fix floor** again
  (or `frame-floor set <value>`) once the room is stable. `-1 cm` / `+1 cm` are
  safe at any time.
- **Never compensate twice.** If Stage is correct, the adapter must be `0.0`.
  Every `1 cm` of Stage error shows up as ~`1 cm` of height error; a non-zero
  adapter is only for a game whose own floor handling is off.
- **Restart the game after changing the adapter.** `floor_offset` is read when
  the OpenXR session is created.
- **Beat Saber overwrites `PlayerData.dat`** (`automaticPlayerHeight=true`), so
  the adapter is the usable control, not the save file.
- **`floor_calibration_on_start=false`** on purpose: a calibration on every
  shell start would bake in a table/room-only floor when the headset is set
  down.
- A room relocalisation changes the PICO floor by a large amount (here
  `-0.046 -> -0.822`). Re-run Fix/Auto after it; do not hand-edit Stage to the
  old number.

## Source, build, deploy

Commits on the Frame Shell tree:

- `f04c94b` - Beat Saber success state: floor/height controls, room-mesh floor
  producer, dashboard floor buttons.
- `20c3d93` - floor menu wired to the controller fix (reverted).
- `c0fa8bb` - **current**: Auto/Fix use the PICO tracker floor, controller
  button removed, producer restored to `89de061`.

Build on the headset catalog (Rust 1.99 at `/opt/cargo`, source `/work/wayvr`):

    h=/data/var/tmp/pico4-build/host
    for m in proc dev sys; do mountpoint -q "$h/$m" || mount --bind "/$m" "$h/$m"; done
    chroot "$h" /bin/bash -lc '
      export PATH=/opt/cargo/bin:$PATH CARGO_HOME=/opt/cargo RUSTUP_HOME=/opt/rustup
      cd /work/wayvr
      cargo build --locked --release -p wayvr --lib \
        --no-default-features --features openxr,wayland,feat-monado-metrics'
    # /work/wayvr/target/release/libwayvr.so  (~1.5 min incremental)

Deploy:

    L=~/.local/share/frame-shell/lib
    cp -a "$L/libwayvr.so" "$L/libwayvr.so.pre-<name>"
    install -o steamos -g steamos -m 755 <built>/libwayvr.so "$L/libwayvr.so"
    systemctl --user restart frame-shell
    /data/frame-shell/bin/frame-floor status

## Backups and rollback

Library backups in `~/.local/share/frame-shell/lib/`:

- `libwayvr.so.pre-beatsaber-state` - controller-era library before the revert
  to `f04c94b`.
- `libwayvr.so.pre-bsbuttons` - `f04c94b` library before the `20c3d93` build.
- `libwayvr.so.pre-picobuttons` - `20c3d93` library before the final
  `c0fa8bb` build.
- `libwayvr.so.pre-floor-menu`, `pre-headorigin`, `pre-floor-values`, ... -
  earlier floor work.

Other backups: git branch/tag `backup-controller-solution-2026-11-29`
(`de50a7b`), Beat Saber `settings.conf`/`framebridge.conf`
`*.pre-beatsaber-revert`, `zz-saved-state.json5.pre-beatsaber-revert`,
`game.apk.pre-floor`.

Rollback:

- Floor menu/library: install `libwayvr.so.pre-bsbuttons` (or any `pre-*`),
  restart `frame-shell`.
- Producer: `git show 89de061:scripts/frame-floor-estimate >
  scripts/frame-floor-estimate` (current), or restore the f04c94b mesh script.
- Beat Saber height: set Stage with `frame-floor set <Y>`; adapter to `0.0`
  in both settings files and relaunch the game.
- APK adapter: restore `game.apk.pre-floor`.

## Still open

The **passthrough camera picture** is reported as wrong (the floor looks right
without passthrough). It is a separate path (WiVRn/FramePort camera pose and
projection) and is not covered here; no changes were made to it for this fix.
