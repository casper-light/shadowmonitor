# ShadowMonitor

ShadowMonitor is a system monitor for Arch Linux. It watches processes, CPU, memory, disks, network, temperatures, connections, systemd services, and startup apps, and keeps about 30 minutes of samples on screen. Process actions check that the PID still belongs to the process you selected.

## Screenshots

![ShadowMonitor Processes view](docs/screenshots/processes.png)

![ShadowMonitor Performance view](docs/screenshots/performance.png)

## Features

- Processes in Apps, List, and Tree views, with search, sort, end, kill, and nice
- Performance for CPU (per logical processor), memory, disks, network, pressure, battery, GPU, and temperature sensors
- TCP and UDP connections, and ending the process that owns one
- systemd system and user services: start, stop, restart
- XDG autostart apps: enable and disable by writing your user autostart file
- History for the last 1, 5, 15, or 30 minutes, including the busiest processes at a moment
- Find which processes have a file open or mapped
- `--dump` prints one sample without opening a window

## Install on Arch

From this directory:

```bash
makepkg -si
```

That builds the release binary and installs `shadowmonitor`, the desktop entry, the icon, and the manual page. Build and runtime dependencies are `gtk4`, `libadwaita`, `systemd`, `cargo`, and `pkgconf`. Optional runtime tools: `iproute2` (`ss`, for per-process network rates) and `iw` (for Wi-Fi network names).

To clone and build from source:

```bash
git clone https://github.com/casper-light/shadowmonitor.git
cd shadowmonitor
cargo run --release
```

## Shortcuts

| Action | Keys |
| --- | --- |
| Switch pages | Ctrl+1 … Ctrl+9 |
| Search | Ctrl+F |
| End process | Delete |
| Kill process | Shift+Delete |
| Details | Enter |
| Sample now | F5 |
| Pause updates | Ctrl+. |
| Quit | Ctrl+Q |

## Permissions

A normal user sees every process's CPU and memory. Ending another user's process, raising priority above 0, or starting a system service needs the usual Linux permissions. `systemctl` asks through polkit when the desktop has an authentication agent. ShadowMonitor will not signal PID 1, will not signal itself, and will not stop `systemd-logind`, `dbus`, `polkit`, or the other session-critical units listed in the source.

Closing one socket without ending its process is not offered. On Linux that needs `CAP_NET_ADMIN`. End the owning process instead.

## Data

Samples come from `/proc`, `/sys`, and `systemctl`. History stays in memory for the session (1,800 one-second points). Disabling a system startup entry copies that desktop file into `~/.config/autostart` and sets `Hidden=true`, which is how the autostart spec overrides a system file. Nothing is sent off the machine.

## Architecture

- `src/parse.rs` — pure, I/O-free parsers for `/proc`, `/sys`, `ss`, and DRM `fdinfo`
- `src/sample.rs` — background sampling thread publishing immutable `Arc` snapshots
- `src/actions.rs` — PID-start-time-verified signaling, renice, `systemctl`, and open-file lookup
- `src/startup.rs` — XDG autostart discovery and user override writer
- `src/model.rs` — shared snapshot and history types
- `src/format.rs` — human-readable sizes, rates, uptime, and timestamps
- `src/ui/` — GTK4/libadwaita interface, Cairo sparklines, and context menus

## License

Copyright (C) 2026 Casper Light. Licensed under GNU AGPL-3.0-or-later. See `LICENSE`.
