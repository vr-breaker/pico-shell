# Display refresh rate (72 / 90 Hz)

Working as of 2026-11-29 on the PICO 4 Frame Shell.

## Where it is

**Dashboard → Monado → General settings → Display refresh rate**: one radio
button per rate the runtime reports, the current rate next to them, and a hint
that the choice is kept for the next start. On the PICO 4 the runtime reports
`72.0` and `90.0`; a device with other modes would list those instead, because
the list is read from the runtime at run time (nothing is hard-coded in the
shell).

The control is in the Monado tab because the rate belongs to Monado's
direct-mode display, next to brightness and the lens separation.

## How it works

    radio box -> DashInterface::display_refresh_rate_set
              -> AppState.display_refresh.pending + GeneralConfig.display_refresh_rate_hz
              -> frame loop: xrRequestDisplayRefreshRateFB
              -> Monado compositor -> direct-mode display target
              -> DRM atomic mode set (same framebuffer, new vtimings)

- `XR_FB_display_refresh_rate` is enabled in `backend/openxr/helpers.rs` when
  the runtime has it; the menu disappears when it does not.
- `xrEnumerateDisplayRefreshRatesFB` fills the radio buttons and
  `xrGetDisplayRefreshRateFB` the "current" label. `xrRequestDisplayRefreshRateFB`
  is called from the frame loop after the dashboard task, so the request runs
  on the compositor's thread.
- The choice is written to `zz-saved-config.json5` as `display_refresh_rate_hz`
  immediately, and re-applied at every start (shell restart, reboot) if the
  runtime still lists it.

## Monado side

Patch: `system/packages/phoenix/pico4-monado/monado-display-refresh-rate.patch`
(applied by the `pico4-monado` PKGBUILD; `pkgrel=19`).

The direct-mode target previously only chose a mode at startup. The patch:

- `comp_window_direct.c`: reports the connector's rates
  (`comp_window_direct_get_refresh_rates`), validates a request, and on apply
  destroys the old surface, creates one for the requested mode and calls
  `vkReleaseDisplayEXT`.
- `comp_target_swapchain.c`: a pending rate makes `present` return
  `VK_ERROR_OUT_OF_DATE_KHR`; the renderer then re-creates the swapchain, and
  `create_images` performs the switch first. The pacer is re-created with the
  new interval.
- `comp_window_vk_display.c`: enables `VK_EXT_direct_mode_display`, which the
  WSI needs for `vkReleaseDisplayEXT`.

Why the release matters: Mesa's display WSI (`wsi_common_display.c`) only
commits new timings when its connector is not `active`
(`drm_atomic_commit` does the mode set only then). `vkReleaseDisplayEXT` clears
that state; the next present then sets the new mode. Without it the request
"succeeds" but the panel stays at 90 Hz.

## Verified

- Console check of the panel: `modetest -c -p` shows
  `4320x2160 72.01` in the CRTC's mode after a 72 Hz request, `90.00` after a
  90 Hz request; `/sys/kernel/debug/dri/0/crtc-0/status` reports 71-72 fps and
  89-90 fps.
- Monado log: `Display refresh rate changed to 72.00 Hz` /
  `... 90.00 Hz`, with `Display released for the mode change: VK_SUCCESS`.
- A saved `display_refresh_rate_hz: 72.0` is applied on shell start (the panel
  reaches 71-72 fps before any click).
- The Monado tab shows **72 Hz / 90 Hz**, the current rate, and the selected
  radio; a screenshot of the tab is in the session log
  (`/home/steamos/Pictures/FrameShell/`).

## Rollback

- UI/library: `~/.local/share/frame-shell/lib/libwayvr.so.pre-refreshrate`,
  then `systemctl --user restart frame-shell`.
- Runtime: `/data/frame-shell/bin/monado-service-roomview.pre-refreshrate`,
  then `systemctl restart pico4-monado`.
- Config: remove `display_refresh_rate_hz` from
  `~/.config/wayvr/conf.d/zz-saved-config.json5` (or set it to `90.0`).
- Source: `git revert` of the `frame-shell` commit and of the
  `pico4-monado` PKGBUILD/patch commit.
