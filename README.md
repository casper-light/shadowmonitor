# ShadowMonitor

ShadowMonitor is a system monitor for Arch Linux. It watches processes, CPU, memory, disks, network, temperatures, connections, systemd services, and startup apps, and keeps about 30 minutes of samples on screen. Process actions check that the PID still belongs to the process you selected.

## Screenshots

![ShadowMonitor Processes view](docs/screenshots/processes.png)

![ShadowMonitor Performance view](docs/screenshots/performance.png)

![ShadowMonitor Settings view](docs/screenshots/settings.png)

## Features

- **Processes:** Apps, List, and Tree views with search, sorting on every column (including Network and GPU), optional accurate **PSS** memory (`smaps_rollup`), end/kill, pause/resume (`SIGSTOP`/`SIGCONT`), nice, **CPU affinity**, and per-process open file inspection
- **Performance:** Per-core CPU with clocks, governor, cache sizes, temp, and PSI; **Memory breakdown bar** (Used, Buffers, Cached, Slab, Shared) with Swap and zRAM devices; **Disks** with model, NVMe/SSD/HDD type, cumulative totals, and **mounted filesystem usage**; **Network** with link speed, MTU, driver, cumulative totals, and IP addresses; **GPU** with driver, PCI slot, power draw, and per-engine bars; **NPU** (`/sys/class/accel`) when present; **Battery** health, cycle count, voltage, energy Wh, and ETA; **Fans & Sensors** (RPM, temps, voltages, power)
- **Connections:** TCP and UDP sockets with All / Established / Listening filter and ending the process that owns one
- **Services & Startup:** systemd system and user units with start, stop, restart, reload, enable, disable, and **journal log viewer**; XDG autostart apps enable/disable
- **History:** 1, 5, 15, or 30 minute charts with hover inspection of busiest processes and **CSV export**
- **Components & Users:** Hardware inventory plus per-user process/CPU/memory summary with active session indicator
- **Settings (persisted):** Dark / Light / Follow system theme, refresh interval (0.5 s / 1 s / 2 s / 5 s), kernel threads toggle, PSS memory toggle, and **Privacy mode** (hides hostname, Wi-Fi SSID, and IP addresses live)
- **Utilities:** Find which processes have a file open or mapped, plus `--dump` and `--dump --json` CLI output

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

- `src/parse.rs` — pure, I/O-free parsers for `/proc`, `/sys`, `ss`, `ip`, swaps, mounts, CPU lists, and DRM `fdinfo`
- `src/sample.rs` — background sampling thread publishing immutable `Arc` snapshots (configurable interval, optional PSS)
- `src/actions.rs` — PID-start-time-verified signaling, renice, CPU affinity, `systemctl`, `journalctl`, and open-file lookup
- `src/config.rs` — persistent settings (`~/.config/shadowmonitor/settings.conf`)
- `src/startup.rs` — XDG autostart discovery and user override writer
- `src/model.rs` — shared snapshot and history types
- `src/format.rs` — human-readable sizes, rates, uptime, and timestamps
- `src/ui/` — GTK4/libadwaita interface, Cairo sparklines/bars, and context menus

## License

Copyright (C) 2026 Casper Light. Licensed under GNU AGPL-3.0-or-later. See `LICENSE`.
