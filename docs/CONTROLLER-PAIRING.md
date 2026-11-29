# Controller pairing: dashboard menu, startup prompt and zero-click scan

Working as of 2026-11-29 on the PICO 4 Frame Shell.

## What the stock PICO OS does

The backup's system image shows two sides of the same station command:

- `/system/bin/pxrcontrollerservice` and
  `/system/lib64/libpxrcontrollerservice.so` expose the Android binder service
  (`PXR.IPxrControllerService`). Its strings include `EnterPairing`,
  `SetUnbondCallback`, `GetControllerStatus` and the persisted binding files
  `/mnt/vendor/persist/ndi/controllerbindstate1` and
  `/mnt/vendor/persist/ndi/controllerbindstate2` (one per hand).
- `ControllerUpgrade.apk` contains `libcontroller_service.so`, whose JNI
  surface is the same operation:
  `nativeEnterPairing`, `nativeStopPairing`, `nativeUnpairController`,
  `nativeGetControllerBondingState`, `nativeGetControllerStatus` and
  `nativeSetBondingStateCallback`. The Java side calls this
  `startCV2PairingMode` / `enterPairing` / `unpairController`.
- Those calls become the station's radio commands
  `0x02 enter pairing`, `0x03 unbond` and `0x08 stop pairing`, each with one
  hand's mask (`1` left, `2` right). The station answers `BB 01 <command>`
  with byte 4 `1` for done, reports a controller connecting as `A5 02`, and a
  controller unpaired from its own buttons as `A5 05`.
- Pairing is therefore a station-side listen, not a host-side scan: putting a
  controller in pairing mode (hold **Trigger + Home** for 6 s) is enough; the
  station connects it by itself while it is listening. Unbond only forgets the
  controller, which then connects again only after a new pairing.

Frame Shell is Linux userspace, not Android, so it uses the same station
commands through the Monado driver's pairing socket rather than the binder
service.

## The driver's pairing socket

`pico4_station.h` documents the protocol served while Monado owns the station:

- `$XDG_RUNTIME_DIR/pico4-station`, a `SOCK_SEQPACKET` Unix socket.
- `pair left|right [SECONDS]` answers `pairing HAND`, then `paired HAND
  SERIAL` or `timeout HAND`. The client must keep the connection open; hanging
  up stops the listen (`cancelled HAND`).
- `unpair left|right` answers `unpaired HAND`.
- `status` answers `left connected SERIAL` / `left disconnected` and the same
  for right.

The system Monado service runs as root with `XDG_RUNTIME_DIR=/run/pico4-monado`,
while Frame Shell (and SteamVR's overlay settings) run as the `steamos` user.
`pico4_station.c` now creates the socket with mode `0660` and hands it to uid
and gid `1000` (with `0666` as a fallback if the `chown` fails), so the shell can
reach it. This is the only runtime change needed; the protocol is unchanged.

## Frame Shell implementation

- **Backend**: `wayvr/wayvr/src/backend/controller_pairing.rs` owns the socket
  on a worker thread (`controller-pairing`), so the render thread never waits
  for the station. It:
  - polls `status` every 2 s while idle;
  - starts one hand on `Pair`, with a 60 s listen;
  - starts an automatic scan on `StartScan`: `status` first, then alternating
    missing hands with 20 s listens until both are connected or the window is
    closed. A `paired` answer marks that hand connected and the scan moves to
    the other missing hand;
  - sends `unpair` and clears that hand on `unpaired`.
  It tries `$XDG_RUNTIME_DIR/pico4-station` first and then
  `/run/pico4-monado/pico4-station`, so it works both under the system Monado
  service and under a session-owned runtime. `PICO4_STATION_SOCKET` overrides
  the path (used by tests).
- **ABI**: `wlx-common/src/dash_interface.rs` adds
  `ControllerPairingState`, `ControllerSide`, `ControllerPairingAction`, and
  `DashInterface::controller_pairing` / `controller_pairing_action`.
  `wayvr/src/overlays/dashboard.rs` uses the socket's answer as authoritative:
  after an unpair the tracker can still list the controller for a while, and
  treating that ghost as connected kept **Pair** disabled and showed
  “connected” without a serial. The tracked devices are only a fallback when
  the socket is unavailable (another runtime, or it is still starting).
- **Window**: `wayvr/dash-frontend/assets/gui/view/controller_menu.xml` shows
  one row per hand with `Connected` and the serial, or `Pairing…` / `Not
  connected`, followed by **Pair left**, **Unpair left**, **Pair right**,
  **Unpair right**, **Scan for both** and **Stop**. The status line carries the
  worker's state (for example “Listening for a controller…” or “Both
  controllers are connected.”). `update_controller_menu` refreshes it every
  500 ms and disables impossible actions. The long help text and the status
  line use `wrap="1" width="100%"`, so they stay inside the 400 px window.
- **Localization**: all of the window's text (title, heading, side names,
  buttons, statuses, errors and the Trigger + Home help) is under the
  `CONTROLLER_PAIRING.*` translation keys in `en.csv` and every supported
  language JSON (`en`, `de`, `es`, `it`, `ja`, `pl`, `ru`, `zh_CN`). The worker
  returns a structured `ControllerPairingMessage`; the frontend formats it, so
  dynamic messages such as “No controller found (Left)” are translated too.
  Side names in messages are passed as a separate translated argument to avoid
  grammatical-case mistakes.
- **Where to open it**: Settings → Controls → **Controller pairing**. The
  button opens the same window without starting a scan.
- **Startup prompt**: `wayvr/src/frame_shell/keys.rs`, in the existing 5 s
  check, waits 20 s after the shell starts. If this is a PICO 4 and neither
  hand is tracked, it sets `CONTROLLER_PAIRING_REQUEST` and `SHOW_DASHBOARD`.
  The dashboard opens the controller window and immediately sends `StartScan`,
  which is the zero-click flow: no confirmation, the station listens and binds
  a controller that enters pairing mode. If at least one controller is already
  connected, the window is not shown at all. The check runs once per shell
  process.

## Build and deploy

WayVR (in the headset chroot, memory-limited):

    h=/data/var/tmp/pico4-build/host
    for m in proc dev sys; do mountpoint -q "$h/$m" || mount --bind "/$m" "$h/$m"; done
    systemd-run --scope -p MemoryMax=4000M /bin/bash -c \
      'chroot /data/var/tmp/pico4-build/host /bin/bash -lc \
       "export PATH=/opt/cargo/bin:\$PATH CARGO_HOME=/opt/cargo RUSTUP_HOME=/opt/rustup CARGO_BUILD_JOBS=2; \
        cd /work/wayvr && cargo build --locked --release -p wayvr --lib \
        --no-default-features --features openxr,wayland,feat-monado-metrics"'

Install `target/release/libwayvr.so` as
`~/.local/share/frame-shell/lib/libwayvr.so` and restart
`frame-shell.service` as the `steamos` user.

The runtime socket permission fix is in
`system/packages/phoenix/pico4-monado/pico4_station.c` (`pkgrel=21`). In the
headset chroot it rebuilds as `monado-service`:

    cd /work/pico4-monado/build && ninja -j1 monado-service
    strip --strip-unneeded -o /tmp/monado-service-stripped \
      src/xrt/targets/service/monado-service

Install it as `/data/frame-shell/bin/monado-service-roomview` and restart
`pico4-monado.service`. The socket must come back as
`steamos:steamos 0660`:

    ls -l /run/pico4-monado/pico4-station

## Verification

- Real headset, both controllers on: the window shows both serials and “Both
  controllers are connected.”; **Pair** is disabled, **Unpair** is enabled.
- Fake driver socket (`PICO4_STATION_SOCKET=/tmp/...`) reporting two
  disconnected hands: the startup trigger logged
  `request: status`, `request: pair left 20`, `paired left`,
  `request: pair right 20`, `paired right`, then status polls; the window
  showed the scanning message and then “Both controllers are connected.”
- Startup skip: with both controllers connected the journal logged
  `Controller pairing: a controller is connected, not showing the pairing
  window` 20 s after the shell started.
- The temporary `/home/steamos/ui-controller` and `/home/steamos/ui-shot`
  triggers and the fake socket drop-in were removed before committing; the
  deployed library was rebuilt from the clean source. The final Russian UI
  (the dashboard's language on this headset) showed “Сопряжение контроллеров”,
  translated side/status/buttons, and the help text wrapped inside the window.

## Troubleshooting

- “Left/Right: connected” with no serial, while `pico4-station status` says
  `left disconnected`: the tracker still had the old device. The menu now
  trusts the driver's binding status, so the hand shows **not connected** and
  **Pair** is enabled. If a pairing attempt is refused, the journal now logs
  `Controller pairing: listening for the … controller…` and the final
  `Controller pairing: …` answer.
- Pairing needs the controller in its own pairing mode: hold **Trigger + Home**
  for 6 seconds while the window is listening (`Pair` or `Scan for both`).

## Rollback

- Library: restore `libwayvr.so.pre-controller-pairing`.
- Runtime: restore `monado-service-roomview.pre-pairing` and restart
  `pico4-monado.service`.
- Source: revert the pairing commits under `frame-shell` and
  `system/packages/phoenix/pico4-monado`; the feature adds no persisted state,
  so unpairing is the only lasting controller-side effect.
