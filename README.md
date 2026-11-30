# McOS-linux

> **Disclaimer:** *NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.*
> *McOS-linux does not distribute game files, JARs, or authentication bypasses. Users must own a legitimate copy of Minecraft: Java Edition and use an authorized launcher (such as Prism Launcher, the Official Launcher, Modrinth App, ATLauncher, or MultiMC).*

An ultra-lightweight **Debian 13 (Trixie)** console operating environment and native **Rust/egui** fullscreen frontend + zero-overhead session harness built to squeeze maximum FPS and stability out of legacy and low-RAM hardware.

Compatible with major Minecraft: Java Edition launchers including **Prism Launcher**, the **Official Launcher**, **Modrinth App**, **ATLauncher**, **MultiMC**, plus any user-supplied AppImage, Flatpak, or shell wrapper.

---

## Demo


https://github.com/user-attachments/assets/52f3af37-4cf4-4a39-b8a4-a23cf1fb6070


## Screenshots

| Console UI — Games & Telemetry | Per-Instance Performance Overrides |
| :---: | :---: |
| ![Hero Console View 1](docs/screenshots/Hero%20Console%20View1.png) | ![Hero Console View 2](docs/screenshots/Hero%20Console%20View2.png) |

| Active Profile Selection | Embedded Terminal (~195 MB Footprint) |
| :---: | :---: |
| ![Hero Console View 3](docs/screenshots/Hero%20Console%20View3.png) | ![Embedded Terminal & Low-RAM Footprint](docs/screenshots/Embedded%20Terminal%20%26%20Low-RAM%20Footprint.png) |

| Universal Launcher Detection |
| :---: |
| ![Settings & Universal Launcher Detection](docs/screenshots/Settings%20%26%20Universal%20Launcher%20Detection.png) |



## Table of Contents

- [Overview & Philosophy](#overview--philosophy)
- [Reference Legacy Hardware Benchmark](#reference-legacy-hardware-benchmark)
- [Architecture](#architecture)
- [Universal Launcher Compatibility Matrix](#universal-launcher-compatibility-matrix)
- [Key Features](#key-features)
- [Step-by-Step Setup Guide](#step-by-step-setup-guide)
- [Configuration Reference](#configuration-reference)
- [Keyboard Controls & Built-in Terminal](#keyboard-controls--built-in-terminal)
- [Troubleshooting](#troubleshooting)
- [License](#license)

---

## Overview & Philosophy

Traditional desktop Linux distributions (GNOME, KDE, XFCE) and Electron-based game storefronts keep background compositors, indexers, desktop daemons, and browser engines resident in memory while you play. On constrained systems — especially 4 GB DDR2 machines or dual-core CPUs — that background tax causes heap starvation, swap thrashing, and OpenGL thread contention.

**McOS-linux** solves this with a strict console architecture:

1. **~195 MB Idle Userspace Footprint:** Minimal Debian 13 + Openbox without a compositor (`picom`), disabling non-essential services (`cups`, `avahi`, `bluetooth`, `cron`, unattended apt timers), capping `systemd-journald` to 8 MB volatile RAM, and shifting OpenSSH to on-demand `ssh.socket` activation (`0 MB` idle RAM).
2. **Zero-Overhead Handoff (`exit 42`):** When you pick an instance or launcher card in `mcos-launcher`, it writes `/tmp/mcos-launch.sh` and **exits completely**. Zero MB of launcher RAM and 0% frontend CPU remain while your game runs. Only after the game exits does `~/.xinitrc` restart `mcos-launcher`.
3. **Bring Your Own Authorized Launcher:** Instead of reimplementing account logins or game asset downloads, `McOS-linux` discovers your legally installed launchers and instances natively and wraps them in pre-launch, runtime, and post-exit performance hooks.

---

## Reference Legacy Hardware Benchmark

`McOS-linux` was engineered and validated on legacy 15-year-old x86_64 hardware paired with a modest GPU:

| Component | Validation Specification | OS / Driver Optimization |
|---|---|---|
| **CPU** | Intel Core 2 Duo E7400 (2C / 2T @ 2.8 GHz) | `performance` CPUfreq governor, disabled background timers, optional per-card `mesa_glthread=false`, optional `--disable-mitigations` opt-in |
| **RAM** | 4 GB DDR2 | 50% `zram` (`lz4`, priority 100), `vm.swappiness=100`, `vm.page-cluster=0`, `earlyoom`, pre-launch `drop_caches` |
| **GPU** | AMD Radeon RX 550 2GB LP | Mesa RadeonSI OpenGL + RADV Vulkan (verifying zero `llvmpipe` fallback) + dynamic `amdgpu` PWM fan curve daemon |
| **Storage** | 500 GB SATA HDD | `vm.vfs_cache_pressure=50`, `ionice -c 2 -n 0` game I/O priority, smart disk swap partition detection / 8 GB fallback swapfile |

Eliminating desktop bloat, avoiding `llvmpipe` software rendering fallback, combining fast `lz4` zram + `earlyoom`, and leveraging Mesa RADV Vulkan unlocks smooth modded gameplay and **200–400 FPS in modern Vulkan workloads** even on legacy Core 2 Duo silicon.

---

## Architecture

```
+-----------------------------------------------------------------------------+
|  Debian 13 (Trixie) Minimal Boot  ->  tty1 autologin  ->  startx (Openbox)  |
+-----------------------------------------------------------------------------+
                                      |
                                      v
+-----------------------------------------------------------------------------+
|  ~/.xinitrc Session Loop                                                    |
|  +-----------------------------------------------------------------------+  |
|  | 1. Launch /usr/local/bin/mcos-launcher (Rust + eframe/egui over X11)  |  |
|  |    - Auto-discovers Prism, MultiMC, Official, Modrinth, ATLauncher,   |  |
|  |      ~/launchers/*.AppImage|*.sh, and custom [[launchers]]            |  |
|  |    - Polls live CPU °C, GPU °C, Free RAM, and network status          |  |
|  +-----------------------------------------------------------------------+  |
|                                     |                                       |
|                      User selects card & presses PLAY                       |
|            Writes /tmp/mcos-launch.sh and exits (code 42, 0 MB RAM)         |
|                                     v                                       |
|  +-----------------------------------------------------------------------+  |
|  | 2. /tmp/mcos-launch.sh Performance Harness (mcos-launcher NOT in RAM) |  |
|  |    Pre-Launch:                                                        |  |
|  |      * sudo -n mcos-drop-caches (reclaim stale Linux page cache)      |  |
|  |      * sudo -n mcos-gpu-fan curve (ramp GPU fan if PWM supported)     |  |
|  |      * sudo -n systemctl stop mcos-net-watch.service                  |  |
|  |    Runtime:                                                           |  |
|  |      * export MALLOC_ARENA_MAX=2 + global & per-card env overrides    |  |
|  |      * ionice -c 2 -n 0 (+ gamemoderun + mangohud --dlsym)            |  |
|  |      * Runs chosen Launcher / Instance directly                       |  |
|  |    EXIT Trap cleanup():                                               |  |
|  |      * Always restores mcos-gpu-fan auto & starts mcos-net-watch      |  |
|  |      * EXIT != 0: extracts crash-reports/*.txt / latest.log / session |  |
|  |        log tail -> /tmp/mcos-last-crash.txt (auto-opens in Terminal)  |  |
|  |      * EXIT == 0: creates zstd world archive in ~/backups/ (max 3)    |  |
|  +-----------------------------------------------------------------------+  |
|                                     |                                       |
|                          Loop returns to step 1                             |
+-----------------------------------------------------------------------------+
```

For contributor details on module boundaries and the sudoers security boundary, see [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

---

## Universal Launcher Compatibility Matrix

| Launcher Backend | Detection Sources | Discovery Mode | Launch Method |
|---|---|---|---|
| **Prism Launcher** | `prismlauncher` in `PATH`, `/usr/bin/prismlauncher`, Flatpak `org.prismlauncher.PrismLauncher`, `*prism*.AppImage` in `~/launchers/` | Individual instance cards (`instances/*/instance.cfg` + `mmc-pack.json`) **plus** Manager card | `prismlauncher --launch "<instance_id>"` (or Flatpak) |
| **MultiMC** | `multimc` / `MultiMC` in `PATH`, `/opt/multimc/MultiMC`, Flatpak, `*multimc*.AppImage` | Individual instance cards (`instances/*/instance.cfg` + `mmc-pack.json`) **plus** Manager card | `multimc --launch "<instance_id>"` |
| **Official Launcher** | `minecraft-launcher` (`/usr/bin/...`), Flatpak `com.mojang.Minecraft` | First-class Launcher card (`~/.minecraft` crash & save integration) | `minecraft-launcher` (or Flatpak) |
| **Modrinth App** | `modrinth-app` / `theseus` in `PATH`, Flatpak `com.modrinth.ModrinthApp`, AppImage in `~/launchers/` | First-class Launcher card | Native binary / AppImage / Flatpak |
| **ATLauncher** | `atlauncher` in `PATH`, Flatpak `com.atlauncher.ATLauncher`, AppImage in `~/launchers/` | First-class Launcher card | Native binary / AppImage / Flatpak |
| **Custom Launchers & Scripts** | `[[launchers]]` in `~/.config/mcos/config.toml` and executable `~/launchers/*.AppImage` or `*.sh` | Direct app cards **and** optional `instances_dir` instance cards with `{instance}` substitution | Custom command + args + env |

If no launcher is installed yet, `McOS-linux` renders an interactive **Get Started** card in the carousel with a one-click **Install Prism** / **Check Launchers** flow in the built-in Terminal.

---

## Key Features

- **Zero-RAM-During-Play Launcher Handoff:** Frontend exits completely before gameplay starts and respawns cleanly when the game session ends.
- **Live Top-Bar Hardware Telemetry:** Displays real-time CPU temperature (`CPU 48°C`), GPU temperature (`GPU 44°C`), available system RAM (`Free 2.9 GB`), and active network state (`ETH` / `WIFI` / `OFFLINE`) every 2 seconds while browsing cards.
- **Per-Card Performance Profiles:** Toggle `MangoHud`, `mesa_glthread=false`, `GameMode`, and `Auto-Backup` independently per game/instance card without cluttering external launcher folders (stored cleanly in `~/.config/mcos/profiles/<sanitized_id>.toml`).
- **Bottom Screen Safe-Zone Slider:** Configurable `0%–40%` bottom margin masks all interactive UI above obscured/damaged bottom display edges or overscan zones.
- **Automated GPU Fan Curve & Network Watchdog Pause:** Boosts `amdgpu` PWM cooling during play (gracefully reporting `GPU Fan: N/A` on iGPUs/laptops without fan PWM) and pauses background gateway ping recovery while playing.
- **Anti-Freeze Memory Stack:** `zram` (`lz4`, 50% RAM), aggressive `vm.swappiness=100`, `earlyoom`, and pre-launch `drop_caches` reclamation.
- **Post-Crash Trace Reader & Rolling `zstd` Backups:** Non-zero exits automatically load crash reports (`crash-reports/*.txt`, `logs/latest.log`, or `/tmp/mcos-session.log`) into the Terminal tab on return; clean exits create rolling `~/backups/<id>-<timestamp>.tar.zst` archives keeping the newest 3 per card.
- **On-Demand SSH & Volatile Journald:** `ssh.socket` uses 0 MB idle RAM until connected; `systemd-journald` is capped to 8 MB in volatile RAM.

---

## Step-by-Step Setup Guide

### 1. Install Minimal Debian 13 (Trixie)

1. Boot the **Debian 13 (Trixie) netinst** ISO (`amd64`).
2. During **Software selection**, uncheck all desktop environments (GNOME, KDE, XFCE, etc.).
3. Keep **only**:
   - `[x] SSH server`
   - `[x] standard system utilities`
4. Create a standard non-root user (for example `gamer` or `mcos`) during installation and finish the install.

### 2. Clone `McOS-linux` and Provision the OS

Log in as your user and run:

```bash
sudo apt-get update && sudo apt-get install -y git
git clone https://github.com/<your-username>/McOS-linux.git
cd McOS-linux
chmod +x setup-mcos.sh mcos-launcher/build-and-install.sh
sudo ./setup-mcos.sh --user "$USER" --install-prism --install-java
```

#### `setup-mcos.sh` CLI Flags

| Flag | Description |
|---|---|
| `--user <username>` | Target console autologin user (defaults to `$SUDO_USER` or `mcos`). Owns `~/.config`, `~/.xinitrc`, `~/launchers/`, and sudoers rules. |
| `--install-prism` | Installs Prism Launcher via Debian APT if available, or sets up Flatpak + Flathub (`org.prismlauncher.PrismLauncher`). |
| `--install-java` | Installs `openjdk-21-jre` (and `openjdk-25-jre` if available) and prints Eclipse Temurin 8 setup guidance for legacy packs. |
| `--disable-mitigations` | **[Opt-In]** Appends `mitigations=off` to GRUB kernel arguments. Reduces side-channel CPU isolation for maximum speed on dedicated single-purpose/offline legacy gaming boxes. Not enabled by default. |
| `-h`, `--help` | Prints full usage summary and exits. |

*Hardware auto-detection:* `setup-mcos.sh` detects AMD (`amdgpu`/`radeonsi` + `firmware-amd-graphics`), Intel, or NVIDIA GPUs via `lspci`/PCI sysfs, detects active Ethernet/Wi-Fi interfaces dynamically (avoiding hardcoded device names), and configures `zram-tools`, `earlyoom`, `systemd-networkd`, and scoped `sudoers.d` rules.

### 3. Install Your Preferred Launcher(s)

Choose any combination:

- **Prism Launcher:** Included if you passed `--install-prism`, or install via Flatpak (`flatpak install flathub org.prismlauncher.PrismLauncher`), APT, or place `PrismLauncher-*.AppImage` in `~/launchers/` and `chmod +x` it. Sign in inside **Open Prism Launcher** and add your instances!
- **Official Minecraft Launcher:** Install Mojang's official `.deb` (`minecraft-launcher`) or `flatpak install flathub com.mojang.Minecraft`.
- **Modrinth App / ATLauncher / MultiMC:** Install natively, via Flatpak, or drop executable `.AppImage` / `.sh` files into `~/launchers/`.

### 4. Build & Install `mcos-launcher`

Install the Rust toolchain (using `rustup`, which is ideal on Debian stable) and compile the native binary:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
cd mcos-launcher
./build-and-install.sh
```

### 5. Reboot into the Console UI

```bash
sudo reboot
```

Debian will auto-login on `tty1`, start bare Xorg + Openbox, and bring up `McOS-linux` fullscreen.

---

## Configuration Reference

### Global Config (`~/.config/mcos/config.toml`)

Edited automatically by the **Settings** tab (atomic write via `config.toml.tmp` -> rename):

```toml
enable_overlay = true
disable_glthread = false
enable_gamemode = true
auto_backup = true
bottom_safe_margin_pct = 0.25
# Optional custom overrides when using non-standard paths:
# prism_dir = "/path/to/PrismLauncher"
# multimc_dir = "/path/to/MultiMC"

[custom_env]
# Optional global environment variables applied to every launched session
# SDL_VIDEODRIVER = "x11"

# Register any custom launcher, Flatpak, AppImage, or wrapper:
[[launchers]]
name = "Custom Modded Client"
command = "~/launchers/custom-client.AppImage"
args = ["--launch", "{instance}"]
instances_dir = "~/custom-instances"
game_dir_hint = "~/custom-instances/.minecraft"

[launchers.env]
__GL_THREADED_OPTIMIZATIONS = "0"
```

### Per-Card Profile Overrides (`~/.config/mcos/profiles/<sanitized_id>.toml`)

Created only when you override a card's setting (`Global` leaves the key unset). McOS-linux never writes files inside external launcher instance folders:

```toml
mangohud = true
disable_glthread = true
gamemode = false
auto_backup = true

[extra_env]
MESA_NO_ERROR = "1"
```

### Custom Cover Artwork (`~/.config/mcos/covers/`)

Drop custom PNG or JPEG banners named `<sanitized_card_id>.png` (or `.jpg`) into `~/.config/mcos/covers/` to replace the generated voxel artwork for any card.

---

## Keyboard Controls & Built-in Terminal

| Shortcut | Action |
|---|---|
| `Left` / `Right`, `A` / `D`, `Tab` | Navigate launcher & instance cards |
| `Enter` / `Space` | Launch focused card (exits frontend via `/tmp/mcos-launch.sh`) |
| `F1` / `F2` / `F3` | Switch between **Games**, **Terminal**, and **Settings** tabs |
| `F5` / `R` | Rescan installed launchers & instances and poll system stats |
| `Ctrl + Alt + K` or `Alt + Shift + Q` | Openbox emergency JVM kill-switch if a modded instance freezes |
| `Ctrl + Alt + F2` | Switch to Linux text console `tty2` |
| `Ctrl + Alt + Escape` | Exit Openbox session back to `tty1` |

The **Terminal** tab includes a persistent console log, command history (`Up`/`Down`), bash `$` prompt, **Install Prism** button, and 6 Quick Actions (`Reset Network & SSH`, `Toggle SSH`, `Kill Stuck Game`, `RAM & ZRAM`, `GPU Fan`, `Check Launchers`).

---

## Troubleshooting

- **Slow FPS / Suspected `llvmpipe` Software Rendering:**
  Open the Terminal tab (or SSH in) and run:
  ```bash
  DISPLAY=:0 glxinfo -B
  ```
  Ensure **Device** / **OpenGL renderer string** reports your actual GPU driver (`radeonsi`, `iris`, `crocus`, `NVIDIA`) rather than `llvmpipe`. If `llvmpipe` appears on AMD, confirm `firmware-amd-graphics` is installed (`lsmod | grep amdgpu`) and your user belongs to `video` and `render` (`groups`).

- **Settings Changes Not Saving / `.config` Permissions:**
  Run `sudo chown -R "$USER:$USER" "$HOME/.config"` (automatically applied by `setup-mcos.sh`). Errors during save are also logged to `/tmp/mcos-launcher.log` and shown as a UI toast.

- **`GPU Fan: N/A` Shown in Terminal:**
  Expected on integrated GPUs (Intel HD/UHD), laptops with EC-controlled fans, or cards without writable `amdgpu` `pwm1_enable` sysfs nodes. McOS-linux leaves fan curves in safe hardware automatic control and exits cleanly with status 0.

- **Stutter or Frame Pacing Spikes on Dual-Core CPUs:**
  Enable **`Dual-Core OpenGL Tuning (mesa_glthread=false)`** globally in **Settings** or per card via **`glthread: OFF`** in the focused card action bar. For older Java 8 modpacks, configuring G1GC thread counts (`-XX:ParallelGCThreads=2 -XX:ConcGCThreads=1`) inside Prism Launcher / MultiMC instance JVM settings also cuts background CPU contention.

---

## License

Released under the [MIT License](LICENSE).
