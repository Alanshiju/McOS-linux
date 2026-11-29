# McOS-linux Architecture Guide

This document describes the internal architecture of `mcos-launcher` and the Debian OS provisioning / privilege boundary created by [`setup-mcos.sh`](../setup-mcos.sh).

---

## 1. Boot-to-Game Lifecycle

```
systemd getty@tty1 autologin
  └─> ~/.bash_profile (exec startx on tty1 when $DISPLAY is unset)
        └─> ~/.xinitrc
              ├─> openbox &
              └─> infinite loop:
                    ├─> rm -f /tmp/mcos-launch.sh
                    ├─> /usr/local/bin/mcos-launcher
                    │     ├─> Normal exit (0) or crash -> respawns
                    │     └─> User clicks Play/Open:
                    │           ├─> writes /tmp/mcos-launch.sh (chmod 0755)
                    │           └─> std::process::exit(42)
                    └─> if /tmp/mcos-launch.sh exists:
                          ├─> /tmp/mcos-launch.sh (0 MB launcher overhead)
                          └─> rm -f /tmp/mcos-launch.sh -> loop restarts mcos-launcher
```

Because `mcos-launcher` calls `std::process::exit(42)` *after* writing `/tmp/mcos-launch.sh`, the X11 GUI closes immediately before the game or external launcher spawns, freeing GPU textures and ~20–40 MB of resident launcher memory for constrained hardware.

---

## 2. Rust Crate Structure (`mcos-launcher/src/`)

| Module | Responsibility |
|---|---|
| [`main.rs`](../mcos-launcher/src/main.rs) | `eframe::App` state loop, top telemetry bar, bottom screen safe-zone clipping (`1.0 - bottom_safe_margin_pct`), horizontal card carousel, per-card profile controls, Terminal tab UI, Settings & Custom Launcher manager, and keyboard navigation. |
| [`backends.rs`](../mcos-launcher/src/backends.rs) | Launcher backend probing (`Prism Launcher`, `MultiMC`, `Official Launcher`, `Modrinth App`, `ATLauncher`), Flatpak + `PATH` + `~/launchers/*.AppImage` resolution, `instance.cfg` + `mmc-pack.json` metadata parser, and custom `[[launchers]]` card builder. |
| [`scanner.rs`](../mcos-launcher/src/scanner.rs) | Orchestrates unified card discovery (`scan_all_cards`), deduplicating overlapping paths (e.g. XDG vs Flatpak vs AppImage claimed binaries), sorting instance cards before app cards, and writing `/tmp/mcos-scan.log`. |
| [`launch.rs`](../mcos-launcher/src/launch.rs) | Generates `/tmp/mcos-launch.sh` (`launch_card`) merging global `LauncherConfig`, backend env, and `CardProfile` overrides; registers `trap cleanup EXIT`, captures `/tmp/mcos-session.log` / `crash-reports/*.txt` on failure into `/tmp/mcos-last-crash.txt`, and performs rolling `zstd` world backups on clean exit. |
| [`config.rs`](../mcos-launcher/src/config.rs) | Atomic TOML persistence for `~/.config/mcos/config.toml` (`LauncherConfig`) and `~/.config/mcos/profiles/<sanitized_id>.toml` (`CardProfile`), XDG path resolution, ID sanitization, and `MangoHud.conf` generation. |
| [`artwork.rs`](../mcos-launcher/src/artwork.rs) | Loads custom banners from `~/.config/mcos/covers/` and external instance PNG/JPG icons (`CoverCache`), plus procedural voxel covers (`CoverTheme`) rendered at 160x90 with `TextureOptions::NEAREST`. |
| [`sysinfo.rs`](../mcos-launcher/src/sysinfo.rs) | Polls `/proc/meminfo` (`MemAvailable`), `/proc/stat` CPU utilization, `/sys/class/hwmon` / `/sys/class/thermal` CPU temperature, `/sys/class/drm/card*/device/hwmon` GPU temperature, and `/sys/class/net` link state. |
| [`commands.rs`](../mcos-launcher/src/commands.rs) | Streams Quick Actions and interactive `$ bash -lc` commands over an `mpsc` channel to the Terminal tab without blocking the egui frame loop, and reads live `amdgpu` PWM fan state (`pwm1_enable`). |

---

## 3. Privilege & Security Boundary

`mcos-launcher` always runs unprivileged as the configured console user (`--user`). Root privileges are strictly isolated to small, allowlisted shell helpers provisioned by `setup-mcos.sh` and validated via `visudo -cf`:

| Sudoers File | Allowed Commands | Purpose |
|---|---|---|
| `/etc/sudoers.d/mcos-power` | `systemctl reboot`, `systemctl poweroff`, `/usr/local/bin/mcos-sysctl-action`, `/usr/local/bin/mcos-drop-caches` | Power confirmation modal, SSH socket toggle, and pre-launch `drop_caches`. |
| `/etc/sudoers.d/mcos-gpu-fan` | `/usr/local/bin/mcos-gpu-fan` | Toggles `mcos-fand.service` (`curve` / `auto` / `toggle` / `status`); returns exit 0 with `N/A` if no `amdgpu` PWM node exists. |
| `/etc/sudoers.d/mcos-net-reset` | `/usr/local/bin/mcos-net-reset` | Flushes DHCP lease on primary detected interface and restarts `systemd-networkd` + active SSH unit. |
| `/etc/sudoers.d/mcos-game-hooks` | `systemctl stop mcos-net-watch.service`, `systemctl start mcos-net-watch.service` | Pauses gateway ping watchdog during gameplay and restores it in the `EXIT` trap. |

---

## 4. Extending with New Backends

1. Add detection logic or a `BackendKind` variant in [`backends.rs`](../mcos-launcher/src/backends.rs).
2. Wire card enumeration into `scan_all_cards` in [`scanner.rs`](../mcos-launcher/src/scanner.rs) and `CoverTheme::from_card` in [`artwork.rs`](../mcos-launcher/src/artwork.rs).
3. Provide `game_dir_hint` inside `LaunchCommandSpec` when known so post-crash trace lookup (`crash-reports/*.txt`, `logs/latest.log`) and rolling `zstd` backups (`saves/`) work automatically without extra launch code.
