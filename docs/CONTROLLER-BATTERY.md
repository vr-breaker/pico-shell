# Controller battery: 3D strips and the dashboard menu

Working as of 2026-11-29 on the PICO 4 Frame Shell.

## Where it shows

- **On the controller models**: a thin strip on the flat bevel at the bottom of
  each handle, just above the power button. The dark frame holds a coloured
  fill that grows from the outer end; the fill is green above 50 %, yellow from
  21 to 50 %, red at 20 % or below, and blue-while-charging is not used on the
  model (the controller does not report charging). The whole strip is hidden
  when that controller's charge is unknown, so a controller that is off or
  not tracked shows nothing.
- **Dashboard → Battery / performance → Controllers**: one row per hand, the
  battery icon tinted with the level and `Left: 80 %` / `Right: 35 %
  (charging)`. Unknown controllers show `Left: –` in grey.

## Data path

    PICO controller radio record (level 0..5)
      -> Monado pico4_controller_get_battery_status  (charge = level / 5)
      -> libmonado mnd_device_battery_status
      -> WayVR update_devices  -> TrackedDevice { soc, charging, role }
      -> dashboard: DashInterface::controller_battery
      -> 3D strips: WayVR sends "controller_battery <left> <right>" to the
         WiVRn client (frame ABI command queue) and the client stores it

The percentage is `round(charge * 100)`, so the PICO 4's five-step scale shows
as 0/20/40/60/80/100 %.

## The 3D strip

- Asset: `wivrn/assets/controllers/battery-bar.glb`, two nodes,
  `battery_bar_bg` (dark frame) and `battery_fill` (x from 0 to 1, anchored at
  its left edge so `scale.x` is the fill).
- `wivrn/client/linux/frame_shell.h` keeps the two levels as atomics. Commands
  starting with `controller_battery ` are consumed in `take_command` (they are
  never queued for a scene), so every scene that polls commands updates them.
- `wivrn/client/scenes/input_profile.cpp` adds the bar as a child of each
  controller model's root node. The transform places it on the bevel next to
  the power button: the long axis across the handle, the normal
  `(±0.009, 0.727, 0.686)` (the button face is the +Y side, mirrored per hand),
  the centre at the button's cover (70.6 mm down the handle), 14.0 mm wide
  and 1.5 mm proud of the bevel. The frame is a 20-segment curved slab (ends
  ~3 mm toward the handle) and the fill is 24 small curved slivers that are
  shown one by one as the level rises: stretching a single fill mesh made its
  curvature diverge from the frame at 40 %, leaving the left strip's fill
  "separate" from the frame. The slivers are authored in metres (the bar root
  has no scale) and each hand clones them for its own material. The GLB's
  primitives now reference their materials (`bg` dark, `fill` green); before
  that they both fell back to the white default, which hid the shape; the first attempt was mirrored in X and inside the surface, which put
  it near the tracking ring. The fill mesh is cloned per hand
  (the glTF cache shares meshes) and gets its own material, whose host-visible
  uniform buffer is rewritten when the level changes, setting both the base
  colour and the emissive factor.
- The strip is a child of the controller entity, so the existing tracking code
  moves it with the controller and hides it with an untracked controller.

## Dashboard menu

- `wayvr/dash-frontend/assets/gui/view/battery_menu.xml`: a **Controllers**
  section with a battery sprite and a label per hand, between the power rows
  and the performance buttons.
- `wayvr/dash-frontend/src/frontend.rs`: `update_battery_menu` reads
  `DashInterface::controller_battery` once a second and sets the text and the
  colours (`BATTERY_OK`, `_MID`, `_LOW`, `_CHARGING`, `_UNKNOWN`).
- `wayvr/wayvr/src/overlays/dashboard.rs` builds it from
  `app.input_state.devices` (roles `LeftHand`/`RightHand`, `soc`, `charging`).
- `wlx-common`: `BatteryState`, `ControllerBattery`, and the
  `DashInterface::controller_battery` method with an empty default for other
  backends.

## Sending and updating

`wayvr/wayvr/src/frame_shell/keys.rs`, in the existing 5 s battery check:
reads the two roles, and when the pair changes logs `Controller battery:
left X%, right Y%` and queues `controller_battery X Y` for the client. A new
controller pair is sent on the next check; a disconnected one sends -1.

## Build and deploy

WayVR (in the headset chroot, memory-limited because 8 parallel C++ jobs once
OOM-killed the running session):

    h=/data/var/tmp/pico4-build/host
    for m in proc dev sys; do mountpoint -q "$h/$m" || mount --bind "/$m" "$h/$m"; done
    systemd-run --scope -p MemoryMax=4000M /bin/bash -c \
      'chroot /data/var/tmp/pico4-build/host /bin/bash -lc \
       "export PATH=/opt/cargo/bin:\$PATH CARGO_HOME=/opt/cargo RUSTUP_HOME=/opt/rustup CARGO_BUILD_JOBS=2; \
        cd /work/wayvr && cargo build --locked --release -p wayvr --lib \
        --no-default-features --features openxr,wayland,feat-monado-metrics"'

WiVRn client (incremental, `-j2` under the same memory cap):

    systemd-run --scope -p MemoryMax=3500M /bin/bash -c \
      'chroot /data/var/tmp/pico4-build/host /bin/bash -lc \
       "cd /work/build-client && ninja -j2"'

Install `target/release/libwayvr.so` as
`~/.local/share/frame-shell/lib/libwayvr.so`, the client
`/work/build-client/bin/wivrn` as
`~/.local/share/frame-shell/bin/frame-shell-client`, and
`battery-bar.glb` to
`~/.local/share/frame-shell/share/wivrn/assets/controllers/`.

Backups: `libwayvr.so.pre-batterybar`, `frame-shell-client.pre-batterybar`.
The asset is new; removing it and reverting the source commits removes the
feature.

## Why the controllers first showed no charge

The controllers were paired and sending packets all along (the station logged
`Battery level 5` / `2`), but `pico4_controller.c` installed
`get_battery_status` without setting `base.supported.battery_status`. libmonado
checks that flag before forwarding the request

    if (!shared_device->supported.battery_status) return MND_ERROR_OPERATION_FAILED;

so every battery look-up through libmonado failed and WayVR's `devices` stayed
empty. The driver now sets

    c->base.supported.battery_status = true;

(`pico4-monado` `pkgrel=20`), and `mnd_root_get_device_battery_status` returns
`present=true, charge=0.4` for the left and `1.0` for the right controller.
No pairing support was missing: the PICO 4 controllers pair over the station
radio exactly as before.

## Inspecting without holding the controllers

With `/home/steamos/ctrl-test` present, the client places both models at fixed
poses in front of the current view (0.38 m forward, 0.02 m down, ±0.16 m to
the sides, rotated 90° about X so the handle points down and the button face
towards the user) and hides the rays. Removing the file returns them to live
tracking. This is how the strip position was checked while the headset lay
still: a shell screenshot showed both strips seated on the bottom bevel.

## Verified

- With the flag fix: `Controller battery: left 40%, right 100%` in the shell
  log; `mnd_root_get_device_battery_status` reports `present=true` and those
  charges for both controllers. The dashboard menu and the 3D strips receive
  these values.
- Dashboard menu before the driver fix: `Controllers` heading, battery icons,
  `Left: –`, `Right: –` (the unknown state).
- Dashboard menu, temporary fake levels 80 % and 35 % (charging): green
  `Left: 80 %` with a green icon and blue `Right: 35 % (charging)` with a blue
  icon; the screenshot is in `~/Pictures/FrameShell`.
- The client loads `battery-bar.glb` in `input_profile` and keeps running; the
  bar node and its material are created for both hands.
- Offline renders of the PICO 4 model with the strip placed at the button's
  bevel: the fill sits above the power button on the visible lower surface.

The PICO 4 controllers report only the five raw levels; while they are asleep
the shell sees no battery and both the menu and the strips show nothing.
