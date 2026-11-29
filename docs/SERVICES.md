# Background services: Monado → Services and the Beat Saber songs manager

Working as of 2026-11-29 on the PICO 4 Frame Shell.

## Monado → Services

The Monado runtime tab has a new **Services** subtab that lists the shell's
background user services, shows their systemd state and network address, and
lets the user start, stop and enable/disable them without a terminal.

### Backend

`wayvr/wayvr/src/backend/services.rs` is the service manager:

- `SERVICES` is the registry: a stable id, the systemd user unit and an optional
  TCP port. Its name and description are the translations `SERVICES.<ID>` and
  `SERVICES.<ID>_DESC`.
- A worker thread named `frame services` runs `systemctl --user show`,
  `start`, `stop`, `enable` and `disable`. The UI reads a cached snapshot, so
  a slow `systemctl` call never blocks a frame. Like the network worker, it
  refreshes every 2 s only while the tab has read the list in the last 10 s.
- The address comes from `ip -o -4 addr show scope global`; the first wireless
  or wired global address wins (`usb0`'s gadget address is only a fallback).
- `ServiceStatus` in `wlx-common/src/dash_interface.rs` carries the unit,
  `ActiveState`, `UnitFileState`, the installed flag, the port, the address and
  the last command error; `ServiceCommand` is Start/Stop/SetAutostart.
- The dashboard implements `services_list` / `service_command` through
  `crate::backend::services`; the defaults return an empty list on backends
  without systemd.

### UI

`wayvr/dash-frontend/src/tab/monado.rs` gains a `SubtabServices` and
`gui/tab/monado_tab_services.xml`:

- one group box per service with its translated name and description;
- a coloured state word (`active` green, `failed` red, transitional yellow,
  `not installed` grey);
- the unit name and `http://<address>:<port>` when it has a web interface;
- **Start**, **Stop** and an **Autostart** checkbox, disabled when they cannot
  apply, and a red line for the last error;
- **Refresh**, plus a 2 s automatic refresh; the tab is listed next to Process
  list, General settings and Debug info.

All text is translated under `SERVICES.*` for en/de/es/it/ja/pl/ru/zh_CN.

### Managed units in this build

| Id | Unit | Port |
| --- | --- | --- |
| `beat_saber_songs` | `beat-saber-songs.service` | 8099 |
| `floor_estimate` | `frame-floor-estimate.service` | — |

Add another unit to `SERVICES` and its two translation keys to manage it.

## Beat Saber songs web manager

`headset/beat-saber-songs` is a single-file Python 3 service (standard library
only, no `pip` packages) that manages the headset's Beat Saber custom songs
over the local network.

### Where things live

On this headset Beat Saber is the Quest build run through Lepton, so SongCore's
directory is the active path:

```
~/Applications/quest-frame/com.beatgames.beatsaber/lepton-data/external/
  ModData/com.beatgames.beatsaber/Mods/SongCore/
    CustomLevels            -> symlink, the active playlist
    CustomLevels.playlists/<playlist>/<song>/
    CustomLevels.disabled/<playlist>/<song>/
    CustomLevels.staging/<playlist>/<song>/
```

The playlists, disabled and staging stores are siblings of the active path, on
the same filesystem, so:

- switching playlists repoints `CustomLevels` with `os.replace` on a symlink
  (atomic and zero-copy);
- disabling a song renames its folder into `CustomLevels.disabled` and enabling
  renames it back;
- deleting a song removes its folder;
- uploading while Beat Saber runs renames the extracted song into
  `CustomLevels.staging`; the watcher renames it into the playlist once the
  game exits, so nothing is copied.

On the first start, a real (non-symlink) `CustomLevels` is adopted as the
`Default` playlist: its entries are renamed into
`CustomLevels.playlists/Default` and the symlink is created. The service
refuses to adopt or move songs while Beat Saber is running. The active
playlist is also stored in `CustomLevels.playlists/.state.json`.

Steam/Proton installs (`.../Beat Saber_Data/CustomLevels`) are auto-detected
too; `--data-dir` overrides detection.

### Metadata and media

For each song folder the service reads `Info.dat` or `info.dat` (case
insensitive) and accepts both the v2 `_songName`-style keys and the v4
`song`/`audio` objects:

- title, sub-name, artist, mapper and BPM;
- `_coverImageFilename` / `coverImageFilename`, served at
  `/api/song/cover`;
- `_songFilename` / `audio.songFilename`, served at `/api/song/audio` with
  `audio/ogg` and HTTP Range support (Beat Saber `.egg` files are Ogg Vorbis);
- `_previewStartTime` / `_previewDuration`, used by the Preview button;
- `_difficultyBeatmapSets` / `difficultyBeatmapSets`, flattened into
  characteristic + difficulty chips. The chips use Beat Saber's difficulty
  colours: Easy green, Normal blue, Hard orange, Expert red, Expert+ purple,
  with a neutral grey for custom names. `ExpertPlus`, `Expert Plus`,
  `expert_plus` and `Expert+` all match the same difficulty and are shown as
  **Expert+**.

Duration comes from the Info.dat when present, otherwise from the Ogg granule
position, a WAV header, or `ffprobe` as a fallback.

### Playlists, upload and tracks

The web page (`http://<headset-ip>:8099/`) has:

- playlist buttons with song counts, a pending count while uploads are queued,
  and a dot on the active one; **Create playlist**, **Make active** (instant
  switch; disabled while the game runs) and **Delete playlist** (only empty,
  non-active playlists);
- an upload control that accepts one or more `.zip` files; flat BeatSaver zips
  become one folder named after the archive, nested/multi-song zips keep their
  top-level folder, and path traversal, symlink entries and `__MACOSX` are
  rejected (256 MB per request, 1 GB unpacked). A large selection is sent in
  batches of at most 8 archives or 64 MiB and the results are combined, so a
  50-song selection does not approach the request limit and never shows a
  browser `NetworkError`. If a request is still over the limit, the server
  drains it and returns the JSON error instead of resetting the connection;
- while Beat Saber is running, uploads are extracted into the staging queue
  instead of being rejected. They appear in a **Pending (will be moved after
  Beat Saber closes)** section with that badge, plus **Preview** and **Cancel
  upload**; the playlist button shows `+N pending`. Switching, disabling,
  enabling and deleting installed/disabled songs stay locked until the game
  closes. A watcher moves queued songs into their playlist as soon as the game
  exits (and at startup after a crash, if the game is closed);
- a card per song with cover, title, artist/mapper, BPM/duration, difficulty
  chips, **Preview** (starts at the preview offset in a shared player),
  **Disable** / **Enable** and **Delete** (with a confirmation);
- a Disabled tracks section for the selected playlist.

Before a zip is extracted, the service checks for duplicates in the target
playlist and in its staging queue. A song is the same when the folder or zip
name matches (case and whitespace insensitive), when the BeatSaver key prefix
matches (`291b9 ...`), or when the normalized `_songName` +
`_songAuthorName` + `_levelAuthorName` (v4 `song.title` / `song.author` /
`song.mappers`) match. A duplicate is never extracted a second time; the
upload response and the page report it as **already installed** or **already
queued**. Duplicates inside one archive are caught the same way.

The JSON API used by the page:

| Method | Path | Body / query |
| --- | --- | --- |
| GET | `/api/state` | active playlist, playlists (songs/disabled/staged), game_running, staged_total, staging_dir, address, port, data_dir |
| GET | `/api/songs` | `playlist`, optional `disabled=1` or `staged=1` |
| POST | `/api/playlists` | `{name}` |
| POST | `/api/playlists/switch` | `{name}` |
| DELETE | `/api/playlists` | `?name=` |
| POST | `/api/upload` | multipart `file` (one or more), `?playlist=`; returns `imported`, `queued`, `duplicates`, `warnings`, `game_running` |
| POST | `/api/songs/disable` | `{playlist, folder}` |
| POST | `/api/songs/enable` | `{playlist, folder}` |
| DELETE | `/api/songs` | `?playlist=&folder=&disabled=0|1&staged=0|1` |
| GET | `/api/song/audio` | `?playlist=&folder=&disabled=0|1&staged=0|1` |
| GET | `/api/song/cover` | same |
| GET | `/api/health` | `{"ok":true}` |

There is no authentication: the service listens on the local network, as
requested for a desktop-browser manager. Keep it off untrusted networks.

### Install and run

On the headset as the desktop user:

```sh
./headset/beat-saber-songs-install.sh
```

This installs `~/.local/share/frame-shell/bin/beat-saber-songs` and
`~/.config/systemd/user/beat-saber-songs.service`. The unit is
`PartOf=frame-shell.service` and `WantedBy=frame-shell.service`, so enabling it
in Monado → Services starts it with the shell; it can also be started and
stopped from that tab. The default port is 8099; the unit and the registry must
agree if it is changed.

Manual equivalent:

```sh
install -Dm755 headset/beat-saber-songs ~/.local/share/frame-shell/bin/beat-saber-songs
install -Dm644 headset/beat-saber-songs.service ~/.config/systemd/user/beat-saber-songs.service
systemctl --user daemon-reload
```

### Verification on this headset

- `/api/state` reported `Default (1)` and `Test (10)` playlists, the LAN
  address `10.247.207.128:8099`, and the resolved SongCore path.
- Ten BeatSaver zips were uploaded through the web API into `Test`; covers,
  Japanese and Latin titles, artists, mappers, BPM, durations and difficulty
  sets all parsed.
- Switching to `Test` atomically repointed the symlink; the directory then
  contained the ten songs, and switching back restored the one `Default` song.
- Disabling and re-enabling `The Phoenix` moved it between
  `CustomLevels.disabled/Test` and the active playlist.
- Firefox loaded a `.egg` preview (`audio/ogg`, duration 92.6 s) and the page
  rendered the covers and cards; the static page and API were also checked with
  `curl`.
- With Beat Saber actually running, a zip uploaded to a new `QueueTest`
  playlist returned `queued` and appeared under **Pending (will be moved after
  Beat Saber closes)** with that badge; the same zip again returned a
  `queued` duplicate, and `The Phoenix` uploaded to `Test` returned an
  `installed` duplicate. The queued upload was canceled and `QueueTest`
  removed afterwards.
- A fake game process was used locally to let the watcher see the transition:
  queued songs moved into the playlist on exit, a service restart with the
  game closed migrated leftovers, and a renamed zip (same Info.dat metadata)
  was rejected by the metadata check while a different zip with the same
  BeatSaver key prefix was rejected by the key check.
- A 50-song selection (`373,869,433` bytes in `~/Загрузки/beatsabertracks/Best`)
  uploaded to the `Best` playlist through the page as 8 requests and installed
  all 50; every `/api/upload` returned 200 and the page reported `Installed 50
  songs` without a `NetworkError`. The server log showed the 8 POSTs.
- The services backend reports `Beat Saber songs` active at
  `http://10.247.207.128:8099` and `Room floor estimate` active with no
  address (both units were verified with `systemctl --user show`); Start, Stop
  and Autostart map to `systemctl --user start/stop/enable/disable` on those
  user units, and the tab is in the deployed library.

## Rollback

- Library: restore `libwayvr.so.pre-services` and restart
  `frame-shell.service`.
- Web manager: `systemctl --user disable --now beat-saber-songs.service`, then
  remove `~/.local/share/frame-shell/bin/beat-saber-songs` and
  `~/.config/systemd/user/beat-saber-songs.service`.
- The active path is still a symlink to a playlist. To go back to a plain
  directory, stop the manager, move the wanted song folders out of
  `CustomLevels.playlists/<playlist>` into a real `CustomLevels` directory, and
  remove the symlink. Remove `CustomLevels.staging` if a queued upload is still
  waiting. No song data is ever rewritten by the manager.
