#!/usr/bin/env bash
# ==============================================================================
# setup-mcos.sh - Portable, Hardware-Aware Debian 13 (Trixie) Provisioning Script
#                 for McOS-linux
# ==============================================================================
# Safe to run multiple times (idempotent). Designed for a fresh, minimal
# Debian 13 (Trixie) netinst installation with no desktop environment.
# ==============================================================================

set -euo pipefail

# ------------------------------------------------------------------------------
# 0. Pre-flight Checks & CLI Argument Parsing
# ------------------------------------------------------------------------------
usage() {
    cat <<'USAGE'
McOS-linux Debian 13 Provisioning Script

Usage:
  sudo ./setup-mcos.sh [OPTIONS]

Options:
  --user <username>       Target console user (defaults to $SUDO_USER or 'mcos')
  --install-prism         Install Prism Launcher (via APT if available, else Flatpak)
  --install-java          Install OpenJDK 21 / 25 JRE + print optional Temurin 8 steps
  --disable-mitigations   [OPT-IN] Add 'mitigations=off' to GRUB for dedicated
                          offline/single-purpose legacy gaming CPUs (reduces host
                          isolation against side-channel hardware vulnerabilities)
  -h, --help              Show this help message and exit

Examples:
  sudo ./setup-mcos.sh --user gamer --install-prism --install-java
USAGE
}

TARGET_USER="${SUDO_USER:-}"
if [[ -z "${TARGET_USER}" || "${TARGET_USER}" == "root" ]]; then
    TARGET_USER="mcos"
fi

OPT_INSTALL_PRISM=0
OPT_INSTALL_JAVA=0
OPT_DISABLE_MITIGATIONS=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        --user)
            if [[ $# -lt 2 || -z "${2:-}" ]]; then
                echo "[ERROR] --user requires a non-empty username." >&2
                exit 1
            fi
            TARGET_USER="$2"
            shift 2
            ;;
        --install-prism)
            OPT_INSTALL_PRISM=1
            shift
            ;;
        --install-java)
            OPT_INSTALL_JAVA=1
            shift
            ;;
        --disable-mitigations)
            OPT_DISABLE_MITIGATIONS=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "[ERROR] Unknown argument: $1" >&2
            usage >&2
            exit 1
            ;;
    esac
done

if [[ "${EUID}" -ne 0 ]]; then
    echo "[ERROR] Please run this script as root (e.g., sudo ./setup-mcos.sh)." >&2
    exit 1
fi

if [[ "${TARGET_USER}" == "root" || -z "${TARGET_USER}" ]]; then
    echo "[ERROR] Target user cannot be root. Pass --user <username>." >&2
    exit 1
fi

if ! id "${TARGET_USER}" &>/dev/null; then
    echo "[ERROR] User '${TARGET_USER}' does not exist." >&2
    echo "        Create it first or pass --user <existing_username>." >&2
    exit 1
fi

TARGET_HOME="$(getent passwd "${TARGET_USER}" | cut -d: -f6)"
if [[ -z "${TARGET_HOME}" || ! -d "${TARGET_HOME}" ]]; then
    echo "[ERROR] Invalid home directory for user '${TARGET_USER}'." >&2
    exit 1
fi

LAUNCHER_BIN="/usr/local/bin/mcos-launcher"

log() {
    printf '\n[mcos-setup] %s\n' "$*"
}

warn() {
    printf '\n[mcos-setup][WARN] %s\n' "$*" >&2
}

# ------------------------------------------------------------------------------
# 1. APT Repositories (Ensure contrib & non-free-firmware)
# ------------------------------------------------------------------------------
log "Configuring APT repositories (contrib, non-free, non-free-firmware) for '${TARGET_USER}'..."

if [[ -f /etc/apt/sources.list.d/debian.sources ]]; then
    if ! grep -q "non-free-firmware" /etc/apt/sources.list.d/debian.sources; then
        sed -i -E 's/^(Components:.*)$/\1 contrib non-free non-free-firmware/' /etc/apt/sources.list.d/debian.sources
    fi
elif [[ -f /etc/apt/sources.list ]]; then
    if ! grep -q "non-free-firmware" /etc/apt/sources.list; then
        sed -i -E '/^deb / s/$/ contrib non-free non-free-firmware/' /etc/apt/sources.list
    fi
fi

export DEBIAN_FRONTEND=noninteractive
apt-get update -y

# ------------------------------------------------------------------------------
# 2. Core Minimal Xorg, Openbox, Memory Stack & Hardware GPU Detection
# ------------------------------------------------------------------------------
log "Installing core minimal console OS stack and build dependencies..."

CORE_PKGS=(
    xserver-xorg-core
    xserver-xorg-input-libinput
    xinit
    openbox
    wmctrl
    xdotool
    x11-xserver-utils
    mesa-utils
    vulkan-tools
    mangohud
    openssh-server
    ethtool
    pciutils
    alsa-utils
    zram-tools
    earlyoom
    zstd
    iwd
    ca-certificates
    curl
    gnupg
    unzip
    fonts-dejavu-core
    libxrender1
    libxtst6
    libxi6
    build-essential
    pkg-config
    libx11-dev
    libgl1-mesa-dev
    libxkbcommon-dev
)

apt-get install -y --no-install-recommends "${CORE_PKGS[@]}"

if apt-cache show gamemode &>/dev/null; then
    apt-get install -y --no-install-recommends gamemode || true
fi

detect_gpu_vendors() {
    local pci_info=""
    if command -v lspci &>/dev/null; then
        pci_info="$(lspci -nn | grep -iE 'vga|3d|display' || true)"
    fi
    local sys_vendors=""
    for vf in /sys/bus/pci/devices/*/vendor; do
        [[ -r "${vf}" ]] && sys_vendors+=" $(cat "${vf}" 2>/dev/null || true)"
    done

    HAS_AMD=0
    HAS_INTEL=0
    HAS_NVIDIA=0

    if echo "${pci_info}" | grep -qiE 'AMD|ATI|Radeon|\[1002:' || echo "${sys_vendors}" | grep -qi '0x1002'; then
        HAS_AMD=1
    fi
    if echo "${pci_info}" | grep -qiE 'Intel|\[8086:' || echo "${sys_vendors}" | grep -qi '0x8086'; then
        HAS_INTEL=1
    fi
    if echo "${pci_info}" | grep -qiE 'NVIDIA|\[10de:' || echo "${sys_vendors}" | grep -qi '0x10de'; then
        HAS_NVIDIA=1
    fi
}

detect_gpu_vendors
GPU_PKGS=(libgl1-mesa-dri mesa-vulkan-drivers)

if [[ "${HAS_AMD}" -eq 1 ]]; then
    log "Detected AMD GPU — adding amdgpu/radeonsi firmware & Xorg driver..."
    GPU_PKGS+=(firmware-amd-graphics xserver-xorg-video-amdgpu)
fi
if [[ "${HAS_INTEL}" -eq 1 ]]; then
    log "Detected Intel GPU — using Mesa i915/crocus/iris & ANV Vulkan..."
    if apt-cache show firmware-misc-nonfree &>/dev/null; then
        GPU_PKGS+=(firmware-misc-nonfree)
    fi
fi
if [[ "${HAS_NVIDIA}" -eq 1 ]]; then
    warn "Detected NVIDIA GPU. Installing Mesa baseline packages; for optimal proprietary"
    warn "OpenGL/Vulkan performance on supported cards, run: sudo apt-get install -y nvidia-driver"
fi

apt-get install -y --no-install-recommends "${GPU_PKGS[@]}"

for grp in video render audio input; do
    if getent group "${grp}" &>/dev/null; then
        usermod -aG "${grp}" "${TARGET_USER}"
    fi
done

# ------------------------------------------------------------------------------
# 3. Optional Java Runtimes (--install-java) & Prism Launcher (--install-prism)
# ------------------------------------------------------------------------------
if [[ "${OPT_INSTALL_JAVA}" -eq 1 ]]; then
    log "Installing OpenJDK 21 (and OpenJDK 25 if available)..."
    if apt-cache show openjdk-21-jre &>/dev/null; then
        apt-get install -y --no-install-recommends openjdk-21-jre
    elif apt-cache show default-jre &>/dev/null; then
        apt-get install -y --no-install-recommends default-jre
    else
        warn "openjdk-21-jre not found in current APT cache."
    fi

    if apt-cache show openjdk-25-jre &>/dev/null; then
        apt-get install -y --no-install-recommends openjdk-25-jre || true
    fi

    cat <<'JAVA_NOTE'
[mcos-setup] Optional Java 8 Note (for legacy modded instances such as 1.12.2):
  Prism Launcher can automatically download per-instance Java runtimes from inside its UI,
  OR you can add Eclipse Adoptium Temurin 8 manually from https://adoptium.net/installation/linux/
  (Debian Trixie ships OpenJDK 21+ natively, while Adoptium provides temurin-8-jre).
JAVA_NOTE
fi

if [[ "${OPT_INSTALL_PRISM}" -eq 1 ]]; then
    log "Installing Prism Launcher..."
    if apt-cache show prismlauncher &>/dev/null; then
        apt-get install -y --no-install-recommends prismlauncher
    else
        log "prismlauncher is not in Debian APT; installing via Flatpak (Flathub)..."
        apt-get install -y --no-install-recommends flatpak
        flatpak remote-add --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
        flatpak install -y flathub org.prismlauncher.PrismLauncher
    fi
fi

# ------------------------------------------------------------------------------
# 4. Anti-Freeze Memory Stack: zram (lz4, 50% RAM) + Smart Disk Swap + earlyoom
# ------------------------------------------------------------------------------
log "Configuring zram (lz4, 50% RAM), swap tuning, and earlyoom..."

cat > /etc/default/zramswap <<'EOF'
# Managed by setup-mcos.sh (McOS-linux)
ALGO=lz4
PERCENT=50
PRIORITY=100
EOF

systemctl enable --now zramswap.service
systemctl enable --now earlyoom.service 2>/dev/null || true

DISK_SWAP_FOUND=""
while read -r swap_name swap_type swap_size; do
    if [[ "${swap_type}" == "partition" && "${swap_name}" != /dev/zram* ]]; then
        if (( swap_size >= 4000000000 )); then
            DISK_SWAP_FOUND="${swap_name} (${swap_size} bytes)"
            break
        fi
    fi
done < <(swapon --show=NAME,TYPE,SIZE --bytes --noheadings 2>/dev/null || true)

if [[ -n "${DISK_SWAP_FOUND}" ]]; then
    log "Detected existing disk swap partition ${DISK_SWAP_FOUND} (>= 4 GB); skipping /swapfile."
else
    SWAPFILE="/swapfile"
    TARGET_SWAP_BYTES=$((8 * 1024 * 1024 * 1024))

    if [[ -f "${SWAPFILE}" ]]; then
        CURRENT_SWAP_BYTES="$(stat -c%s "${SWAPFILE}" 2>/dev/null || echo 0)"
        if (( CURRENT_SWAP_BYTES < TARGET_SWAP_BYTES )); then
            log "Existing ${SWAPFILE} is smaller than 8 GB (${CURRENT_SWAP_BYTES} bytes); recreating at 8 GB..."
            if swapon --show=NAME --noheadings | grep -qx "${SWAPFILE}"; then
                swapoff "${SWAPFILE}"
            fi
            rm -f "${SWAPFILE}"
        fi
    fi

    if [[ ! -f "${SWAPFILE}" ]]; then
        log "Creating 8 GB fallback swapfile at ${SWAPFILE}..."
        dd if=/dev/zero of="${SWAPFILE}" bs=1M count=8192 status=progress
        chmod 0600 "${SWAPFILE}"
        mkswap "${SWAPFILE}"
    fi

    if ! swapon --show=NAME --noheadings | grep -qx "${SWAPFILE}"; then
        swapon -p 10 "${SWAPFILE}"
    fi

    if ! grep -qE "^${SWAPFILE}[[:space:]]" /etc/fstab; then
        echo "${SWAPFILE} none swap sw,pri=10 0 0" >> /etc/fstab
    fi
fi

cat > /etc/sysctl.d/99-mcos-memory.conf <<'EOF'
# Managed by setup-mcos.sh (McOS-linux)
# Keep VFS inode/dentry caches resident while aggressively preferring fast lz4 zram
vm.vfs_cache_pressure=50
vm.swappiness=100
vm.page-cluster=0
EOF

sysctl --system >/dev/null

# Cap journald to volatile 8 MB in RAM to protect low-RAM disks and memory
install -d -m 0755 /etc/systemd/journald.conf.d
cat > /etc/systemd/journald.conf.d/mcos-tiny.conf <<'EOF'
# Managed by setup-mcos.sh (McOS-linux)
[Journal]
Storage=volatile
RuntimeMaxUse=8M
EOF
systemctl restart systemd-journald.service 2>/dev/null || true

# ------------------------------------------------------------------------------
# 5. Portable Lightweight Networking: systemd-networkd + iwd
# ------------------------------------------------------------------------------
log "Configuring single-stack systemd-networkd (with iwd if Wi-Fi exists)..."

install -d -m 0755 /etc/systemd/network

cat > /etc/systemd/network/20-wired.network <<'EOF'
[Match]
Name=en* eth*

[Network]
DHCP=yes
EOF

cat > /etc/systemd/network/25-wireless.network <<'EOF'
[Match]
Name=wl*

[Network]
DHCP=yes
EOF

# Ensure no conflicting network managers compete with systemd-networkd
for net_svc in networking.service dhcpcd.service NetworkManager.service wpa_supplicant.service; do
    if systemctl list-unit-files "${net_svc}" &>/dev/null; then
        systemctl disable --now "${net_svc}" 2>/dev/null || true
    fi
done

systemctl enable --now systemd-networkd.service

if compgen -G "/sys/class/net/wl*" &>/dev/null; then
    systemctl enable --now iwd.service
else
    log "No wireless interface detected; keeping iwd.service disabled to save RAM..."
    systemctl disable --now iwd.service 2>/dev/null || true
fi

if systemctl list-unit-files systemd-resolved.service &>/dev/null; then
    systemctl enable --now systemd-resolved.service
fi

cat > /usr/local/bin/mcos-wifi <<'EOF'
#!/usr/bin/env bash
# Quick Wi-Fi helper using iwd (iwctl)
set -euo pipefail
if [[ $# -lt 1 ]]; then
    echo "Usage: mcos-wifi <SSID> [passphrase]"
    echo "Available stations:"
    iwctl station list
    exit 1
fi
SSID="$1"
PASS="${2:-}"
IFACE="$(iwctl station list | awk '/station/ {next} /---/ {next} NF>0 {print $1; exit}')"
if [[ -z "${IFACE}" ]]; then
    echo "No wireless interface found." >&2
    exit 1
fi
if [[ -n "${PASS}" ]]; then
    iwctl --passphrase "${PASS}" station "${IFACE}" connect "${SSID}"
else
    iwctl station "${IFACE}" connect "${SSID}"
fi
EOF
chmod 0755 /usr/local/bin/mcos-wifi

# ------------------------------------------------------------------------------
# 6. tty1 Autologin + Console Loop (~/.bash_profile, ~/.xinitrc, Openbox)
# ------------------------------------------------------------------------------
log "Configuring systemd autologin on tty1 for '${TARGET_USER}'..."

install -d -m 0755 /etc/systemd/system/getty@tty1.service.d
cat > /etc/systemd/system/getty@tty1.service.d/autologin.conf <<EOF
[Service]
ExecStart=
ExecStart=-/sbin/agetty --autologin ${TARGET_USER} --noclear %I \$TERM
EOF

install -d -m 0755 /etc/systemd/system.conf.d
cat > /etc/systemd/system.conf.d/mcos-timeout.conf <<'EOF'
[Manager]
DefaultTimeoutStopSec=10s
EOF

append_grub_param() {
    local param="$1"
    [[ -f /etc/default/grub ]] || return 0
    if grep -qE "^GRUB_CMDLINE_LINUX_DEFAULT=.*(^|[[:space:]\"])${param}([[:space:]\"]|$)" /etc/default/grub; then
        return 0
    fi
    log "Adding ${param} to GRUB_CMDLINE_LINUX_DEFAULT..."
    if grep -qE '^GRUB_CMDLINE_LINUX_DEFAULT=""' /etc/default/grub; then
        sed -i "s/^GRUB_CMDLINE_LINUX_DEFAULT=\"\"/GRUB_CMDLINE_LINUX_DEFAULT=\"${param}\"/" /etc/default/grub
    elif grep -qE '^GRUB_CMDLINE_LINUX_DEFAULT=' /etc/default/grub; then
        sed -i -E "s/^(GRUB_CMDLINE_LINUX_DEFAULT=\"[^\"]*)\"/\\1 ${param}\"/" /etc/default/grub
    else
        echo "GRUB_CMDLINE_LINUX_DEFAULT=\"quiet ${param}\"" >> /etc/default/grub
    fi
    GRUB_UPDATED=1
}

GRUB_UPDATED=0
# Apply pcie_aspm=off only when a Realtek r8169 NIC driver is present
if [[ -d /sys/bus/pci/drivers/r8169 ]] || (command -v lspci &>/dev/null && lspci -k | grep -qi 'r8169'); then
    append_grub_param "pcie_aspm=off"
fi

if [[ "${OPT_DISABLE_MITIGATIONS}" -eq 1 ]]; then
    warn "--disable-mitigations enabled: appending 'mitigations=off' to GRUB."
    warn "This trades CPU side-channel vulnerability mitigations for extra speed on"
    warn "dedicated single-purpose / legacy gaming systems."
    append_grub_param "mitigations=off"
fi

if [[ "${GRUB_UPDATED}" -eq 1 ]] && command -v update-grub &>/dev/null; then
    update-grub
fi

systemctl daemon-reload

BASH_PROFILE="${TARGET_HOME}/.bash_profile"
touch "${BASH_PROFILE}"
chown "${TARGET_USER}:${TARGET_USER}" "${BASH_PROFILE}"

sed -i '/# >>> mcos-autostart >>>/,/# <<< mcos-autostart <<</d' "${BASH_PROFILE}"
cat >> "${BASH_PROFILE}" <<'EOF'
# >>> mcos-autostart >>>
if [ -z "${DISPLAY:-}" ] && [ "$(tty)" = "/dev/tty1" ]; then
    exec startx
fi
# <<< mcos-autostart <<<
EOF

XINITRC="${TARGET_HOME}/.xinitrc"
cat > "${XINITRC}" <<EOF
#!/bin/sh
# Managed by setup-mcos.sh (McOS-linux)

if command -v xset >/dev/null 2>&1; then
    xset s off -dpms s noblank
fi

openbox &
sleep 0.5

# Zero-overhead console handoff loop: mcos-launcher exits before game runs
while true; do
    if [ -x "${LAUNCHER_BIN}" ]; then
        rm -f /tmp/mcos-launch.sh
        "${LAUNCHER_BIN}"
        if [ -f /tmp/mcos-launch.sh ]; then
            /tmp/mcos-launch.sh
            rm -f /tmp/mcos-launch.sh
        fi
    else
        echo "mcos-launcher not found at ${LAUNCHER_BIN}."
        echo "Run mcos-launcher/build-and-install.sh to install it."
        sleep 5
    fi
    sleep 0.5
done
EOF
chmod 0755 "${XINITRC}"
chown "${TARGET_USER}:${TARGET_USER}" "${XINITRC}"

OPENBOX_DIR="${TARGET_HOME}/.config/openbox"
install -d -m 0755 -o "${TARGET_USER}" -g "${TARGET_USER}" "${OPENBOX_DIR}"
cat > "${OPENBOX_DIR}/rc.xml" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<openbox_config xmlns="http://openbox.org/3.4/rc">
  <desktops>
    <number>1</number>
  </desktops>
  <keyboard>
    <keybind key="C-A-Escape">
      <action name="Exit"/>
    </keybind>
    <keybind key="C-A-k">
      <action name="Execute">
        <command>pkill -9 -f 'net.minecraft|cpw.mods|fml.loading|org.lwjgl'</command>
      </action>
    </keybind>
    <keybind key="A-S-q">
      <action name="Execute">
        <command>pkill -9 -f 'net.minecraft|cpw.mods|fml.loading|org.lwjgl'</command>
      </action>
    </keybind>
  </keyboard>
  <applications>
    <application class="*">
      <decor>yes</decor>
      <maximized>no</maximized>
      <position force="yes">
        <x>center</x>
        <y>0</y>
      </position>
    </application>
    <application name="mcos-launcher">
      <decor>no</decor>
      <maximized>true</maximized>
    </application>
  </applications>
</openbox_config>
EOF
chown "${TARGET_USER}:${TARGET_USER}" "${OPENBOX_DIR}/rc.xml"

install -d -m 0755 -o "${TARGET_USER}" -g "${TARGET_USER}" "${TARGET_HOME}/launchers"
install -d -m 0755 -o "${TARGET_USER}" -g "${TARGET_USER}" "${TARGET_HOME}/backups"
install -d -m 0755 -o "${TARGET_USER}" -g "${TARGET_USER}" "${TARGET_HOME}/.config/mcos/covers"
install -d -m 0755 -o "${TARGET_USER}" -g "${TARGET_USER}" "${TARGET_HOME}/.config/mcos/profiles"

# ------------------------------------------------------------------------------
# 7. Root Helpers, Dynamic Network Reset/Watchdog & Scoped Sudoers
# ------------------------------------------------------------------------------
log "Installing allowlisted root helpers and scoped sudoers rules..."

cat > /usr/local/bin/mcos-drop-caches <<'EOF'
#!/usr/bin/env bash
# Allowlisted page-cache reclamation helper for pre-launch headroom
set -euo pipefail
sync
echo 3 > /proc/sys/vm/drop_caches
echo "Page cache, dentries, and inodes reclaimed."
EOF
chown root:root /usr/local/bin/mcos-drop-caches
chmod 0755 /usr/local/bin/mcos-drop-caches

cat > /usr/local/bin/mcos-sysctl-action <<'EOF'
#!/usr/bin/env bash
# Root-owned allowlisted helper for McOS-linux Quick Commands
set -euo pipefail

case "${1:-}" in
    ssh-start)
        systemctl disable --now ssh.service 2>/dev/null || true
        systemctl disable --now sshd.service 2>/dev/null || true
        if systemctl list-unit-files ssh.socket &>/dev/null; then
            systemctl enable --now ssh.socket
            echo "SSH socket-activated on port 22 (0 MB idle RAM)."
        elif systemctl list-unit-files ssh.service &>/dev/null; then
            systemctl enable --now ssh.service
        else
            systemctl enable --now sshd.service
        fi
        ;;
    ssh-stop)
        systemctl disable --now ssh.socket 2>/dev/null || true
        systemctl disable --now ssh.service 2>/dev/null || true
        systemctl disable --now sshd.service 2>/dev/null || true
        echo "SSH disabled."
        ;;
    fan-start)
        systemctl start mcos-fand.service
        ;;
    fan-stop)
        systemctl stop mcos-fand.service
        ;;
    drop-caches)
        exec /usr/local/bin/mcos-drop-caches
        ;;
    *)
        echo "Usage: $0 {ssh-start|ssh-stop|fan-start|fan-stop|drop-caches}" >&2
        exit 1
        ;;
esac
EOF
chown root:root /usr/local/bin/mcos-sysctl-action
chmod 0755 /usr/local/bin/mcos-sysctl-action

cat > /etc/sudoers.d/mcos-power <<EOF
${TARGET_USER} ALL=(root) NOPASSWD: /usr/bin/systemctl reboot, /usr/bin/systemctl poweroff, /usr/local/bin/mcos-sysctl-action, /usr/local/bin/mcos-drop-caches
EOF
chown root:root /etc/sudoers.d/mcos-power
chmod 0440 /etc/sudoers.d/mcos-power
if command -v visudo &>/dev/null; then
    visudo -cf /etc/sudoers.d/mcos-power
fi

cat > /usr/local/bin/mcos-net-reset <<'EOF'
#!/usr/bin/env bash
# Dynamically detect active wired/wireless interface, renew DHCP, and refresh SSH
set -euo pipefail

detect_primary_iface() {
    local def_iface
    def_iface="$(ip -o route show default 2>/dev/null | awk '{for(i=1;i<=NF;i++) if($i=="dev"){print $(i+1); exit}}')"
    if [[ -n "${def_iface}" && "${def_iface}" != "lo" ]]; then
        echo "${def_iface}"
        return 0
    fi
    for path in /sys/class/net/*; do
        local name
        name="$(basename "${path}")"
        if [[ "${name}" != "lo" && ( "${name}" == en* || "${name}" == eth* || "${name}" == wl* ) ]]; then
            echo "${name}"
            return 0
        fi
    done
    return 1
}

IFACE="$(detect_primary_iface || true)"
if [[ -z "${IFACE}" ]]; then
    echo "No non-loopback network interface detected." >&2
    exit 1
fi

echo "Resetting interface: ${IFACE}"
ip addr flush dev "${IFACE}" || true
ip link set "${IFACE}" down
sleep 0.5
ip link set "${IFACE}" up

systemctl restart systemd-networkd.service
networkctl reconfigure "${IFACE}" || true
sleep 2

if systemctl is-enabled --quiet ssh.socket 2>/dev/null; then
    systemctl restart ssh.socket
elif systemctl is-active --quiet ssh.service 2>/dev/null; then
    systemctl restart ssh.service
elif systemctl is-active --quiet sshd.service 2>/dev/null; then
    systemctl restart sshd.service
fi

ip -4 -br a show "${IFACE}" || true
EOF
chown root:root /usr/local/bin/mcos-net-reset
chmod 0755 /usr/local/bin/mcos-net-reset

cat > /etc/sudoers.d/mcos-net-reset <<EOF
${TARGET_USER} ALL=(root) NOPASSWD: /usr/local/bin/mcos-net-reset
EOF
chown root:root /etc/sudoers.d/mcos-net-reset
chmod 0440 /etc/sudoers.d/mcos-net-reset
if command -v visudo &>/dev/null; then
    visudo -cf /etc/sudoers.d/mcos-net-reset
fi

cat > /usr/local/bin/mcos-net-watch <<'EOF'
#!/usr/bin/env bash
# Portable NIC offload tuning + dynamic default-gateway health monitor
set -u

detect_iface() {
    local def_iface
    def_iface="$(ip -o route show default 2>/dev/null | awk '{for(i=1;i<=NF;i++) if($i=="dev"){print $(i+1); exit}}')"
    if [[ -n "${def_iface}" && "${def_iface}" != "lo" ]]; then
        echo "${def_iface}"
        return 0
    fi
    for path in /sys/class/net/*; do
        local name
        name="$(basename "${path}")"
        if [[ "${name}" != "lo" && ( "${name}" == en* || "${name}" == eth* ) ]]; then
            echo "${name}"
            return 0
        fi
    done
    return 1
}

apply_ethtool() {
    local iface="$1"
    [[ -n "${iface}" ]] || return 0
    # Only tune offload flags when r8169 driver or explicit Realtek Ethernet is present
    local drv=""
    drv="$(basename "$(readlink -f "/sys/class/net/${iface}/device/driver" 2>/dev/null)" 2>/dev/null || true)"
    if [[ "${drv}" == "r8169" ]] && command -v ethtool &>/dev/null; then
        ethtool -K "${iface}" tso off gso off gro off 2>/dev/null || true
        ethtool --set-eee "${iface}" eee off 2>/dev/null || true
    fi
}

LAST_IFACE=""
FAILS=0

while true; do
    IFACE="$(detect_iface || true)"
    if [[ -n "${IFACE}" && "${IFACE}" != "${LAST_IFACE}" ]]; then
        apply_ethtool "${IFACE}"
        LAST_IFACE="${IFACE}"
    fi

    GW="$(ip route show default 2>/dev/null | awk '/default/ {print $3; exit}')"
    if [[ -n "${GW}" ]]; then
        if ping -c 1 -W 2 "${GW}" >/dev/null 2>&1; then
            FAILS=0
        else
            FAILS=$(( FAILS + 1 ))
            if (( FAILS >= 2 )); then
                echo "[mcos-net-watch] Gateway ${GW} unreachable on ${IFACE}; recovering..." >&2
                /usr/local/bin/mcos-net-reset || true
                apply_ethtool "${IFACE}"
                FAILS=0
            fi
        fi
    fi
    sleep 15
done
EOF
chown root:root /usr/local/bin/mcos-net-watch
chmod 0755 /usr/local/bin/mcos-net-watch

# Migrate away from legacy unit name if present from older installs
if systemctl list-unit-files mcos-net-watchdog.service &>/dev/null; then
    systemctl disable --now mcos-net-watchdog.service 2>/dev/null || true
    rm -f /etc/systemd/system/mcos-net-watchdog.service /usr/local/bin/mcos-net-watchdog
fi

cat > /etc/systemd/system/mcos-net-watch.service <<'EOF'
[Unit]
Description=McOS-linux Dynamic Network Health Watchdog
After=network-online.target systemd-networkd.service
Wants=network-online.target

[Service]
Type=simple
ExecStart=/usr/local/bin/mcos-net-watch
Restart=always
RestartSec=5

[Install]
WantedBy=multi-user.target
EOF

systemctl daemon-reload
systemctl enable --now mcos-net-watch.service 2>/dev/null || true

# ------------------------------------------------------------------------------
# 8. On-Demand OpenSSH Socket (0 MB Idle RAM) & MangoHud Safe Config
# ------------------------------------------------------------------------------
log "Configuring on-demand SSH socket activation (0 MB idle RAM) and MangoHud..."

systemctl disable --now ssh.service 2>/dev/null || true
systemctl disable --now sshd.service 2>/dev/null || true
if systemctl list-unit-files ssh.socket &>/dev/null; then
    systemctl enable --now ssh.socket
else
    systemctl enable --now ssh.service 2>/dev/null || systemctl enable --now sshd.service 2>/dev/null || true
fi

MANGOHUD_DIR="${TARGET_HOME}/.config/MangoHud"
install -d -m 0755 -o "${TARGET_USER}" -g "${TARGET_USER}" "${MANGOHUD_DIR}"
cat > "${MANGOHUD_DIR}/MangoHud.conf" <<'EOF'
position=top-left
fps
cpu_temp
gpu_temp
ram
vram
toggle_hud=Shift_R+F12
font_size=18
background_alpha=0.45
EOF
chown -R "${TARGET_USER}:${TARGET_USER}" "${TARGET_HOME}/.config"

# ------------------------------------------------------------------------------
# 9. Portable AMD GPU PWM Fan Curve Daemon (Graceful N/A on Other GPUs)
# ------------------------------------------------------------------------------
log "Installing portable mcos-fand and mcos-gpu-fan helpers..."

cat > /usr/local/bin/mcos-fand <<'EOF'
#!/usr/bin/env bash
# mcos-fand - Lightweight AMD GPU Zero-RPM override & fan curve daemon
set -u

HWMON_DIR=""
for name_file in /sys/class/drm/card*/device/hwmon/hwmon*/name; do
    if [[ -r "${name_file}" ]] && grep -q "amdgpu" "${name_file}"; then
        dir="$(dirname "${name_file}")"
        if [[ -w "${dir}/pwm1_enable" && -w "${dir}/pwm1" ]]; then
            HWMON_DIR="${dir}"
            break
        fi
    fi
done

if [[ -z "${HWMON_DIR}" ]]; then
    echo "GPU Fan: N/A (no writable amdgpu PWM hwmon interface)"
    exit 0
fi

cleanup() {
    if [[ -w "${HWMON_DIR}/pwm1_enable" ]]; then
        echo 2 > "${HWMON_DIR}/pwm1_enable" 2>/dev/null || true
    fi
}
trap cleanup EXIT INT TERM

echo 1 > "${HWMON_DIR}/pwm1_enable"

calc_pwm() {
    local temp_c="$1"
    if (( temp_c <= 45 )); then
        echo 90
    elif (( temp_c < 55 )); then
        echo $(( 90 + (temp_c - 45) * (128 - 90) / 10 ))
    elif (( temp_c < 65 )); then
        echo $(( 128 + (temp_c - 55) * (178 - 128) / 10 ))
    elif (( temp_c < 75 )); then
        echo $(( 178 + (temp_c - 65) * (255 - 178) / 10 ))
    else
        echo 255
    fi
}

while true; do
    if [[ -r "${HWMON_DIR}/temp1_input" ]]; then
        milli_c="$(cat "${HWMON_DIR}/temp1_input" 2>/dev/null || echo 45000)"
        temp_c=$(( milli_c / 1000 ))
        pwm="$(calc_pwm "${temp_c}")"
        echo "${pwm}" > "${HWMON_DIR}/pwm1" 2>/dev/null || true
    fi
    sleep 2
done
EOF
chmod 0755 /usr/local/bin/mcos-fand

cat > /etc/systemd/system/mcos-fand.service <<'EOF'
[Unit]
Description=McOS-linux AMD GPU Fan Curve Daemon
After=multi-user.target

[Service]
Type=simple
ExecStart=/usr/local/bin/mcos-fand
Restart=no

[Install]
WantedBy=multi-user.target
EOF

systemctl daemon-reload
systemctl disable mcos-fand.service 2>/dev/null || true

cat > /usr/local/bin/mcos-gpu-fan <<'EOF'
#!/usr/bin/env bash
# Portable GPU fan control: mcos-gpu-fan [curve|auto|status|toggle]
set -euo pipefail

find_amdgpu_pwm_dir() {
    for name_file in /sys/class/drm/card*/device/hwmon/hwmon*/name; do
        if [[ -r "${name_file}" ]] && grep -q "amdgpu" "${name_file}"; then
            local dir
            dir="$(dirname "${name_file}")"
            if [[ -w "${dir}/pwm1_enable" && -w "${dir}/pwm1" ]]; then
                echo "${dir}"
                return 0
            fi
        fi
    done
    return 1
}

HWMON_DIR="$(find_amdgpu_pwm_dir || true)"
if [[ -z "${HWMON_DIR}" ]]; then
    echo "GPU Fan: N/A (hardware PWM control not present on this GPU)"
    exit 0
fi

ACTION="${1:-toggle}"
case "${ACTION}" in
    curve)
        systemctl start mcos-fand.service
        MODE="CURVE"
        ;;
    auto)
        systemctl stop mcos-fand.service 2>/dev/null || true
        MODE="AUTO"
        ;;
    toggle)
        if systemctl is-active --quiet mcos-fand.service; then
            systemctl stop mcos-fand.service
            MODE="AUTO"
        else
            systemctl start mcos-fand.service
            MODE="CURVE"
        fi
        ;;
    status)
        if systemctl is-active --quiet mcos-fand.service; then
            MODE="CURVE"
        else
            MODE="AUTO"
        fi
        ;;
    *)
        echo "Usage: $0 [curve|auto|status|toggle]" >&2
        exit 1
        ;;
esac

sleep 0.2
STATE="$(systemctl is-active mcos-fand.service 2>/dev/null || true)"
milli_c="$(cat "${HWMON_DIR}/temp1_input" 2>/dev/null || echo 0)"
temp_c="$(( milli_c / 1000 ))"
pwm="$(cat "${HWMON_DIR}/pwm1" 2>/dev/null || echo N/A)"
pwm_en="$(cat "${HWMON_DIR}/pwm1_enable" 2>/dev/null || echo N/A)"

echo "GPU Fan: ${MODE} (mcos-fand=${STATE}) temp=${temp_c}C pwm1=${pwm} pwm1_enable=${pwm_en}"
EOF
chown root:root /usr/local/bin/mcos-gpu-fan
chmod 0755 /usr/local/bin/mcos-gpu-fan

cat > /etc/sudoers.d/mcos-gpu-fan <<EOF
${TARGET_USER} ALL=(root) NOPASSWD: /usr/local/bin/mcos-gpu-fan
EOF
chown root:root /etc/sudoers.d/mcos-gpu-fan
chmod 0440 /etc/sudoers.d/mcos-gpu-fan
if command -v visudo &>/dev/null; then
    visudo -cf /etc/sudoers.d/mcos-gpu-fan
fi

cat > /etc/sudoers.d/mcos-game-hooks <<EOF
${TARGET_USER} ALL=(root) NOPASSWD: /usr/bin/systemctl stop mcos-net-watch.service, /usr/bin/systemctl start mcos-net-watch.service
EOF
chown root:root /etc/sudoers.d/mcos-game-hooks
chmod 0440 /etc/sudoers.d/mcos-game-hooks
if command -v visudo &>/dev/null; then
    visudo -cf /etc/sudoers.d/mcos-game-hooks
fi

# ------------------------------------------------------------------------------
# 10. CPU Performance Governor & Disable Unnecessary Background Bloat
# ------------------------------------------------------------------------------
log "Installing mcos-cpu-perf.service and disabling background daemons/timers..."

cat > /etc/systemd/system/mcos-cpu-perf.service <<'EOF'
[Unit]
Description=McOS-linux CPU Performance Governor
After=multi-user.target

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/bin/sh -c 'for g in /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor; do [ -w "$g" ] && echo performance > "$g" || true; done'

[Install]
WantedBy=multi-user.target
EOF

systemctl daemon-reload
systemctl enable --now mcos-cpu-perf.service 2>/dev/null || true

DISABLE_UNITS=(
    bluetooth.service
    cups.service
    cups-browsed.service
    avahi-daemon.service
    avahi-daemon.socket
    ModemManager.service
    apt-daily.service
    apt-daily-upgrade.service
)

MASK_UNITS=(
    cron.service
    apt-daily.timer
    apt-daily-upgrade.timer
    man-db.timer
    e2scrub_all.timer
    dpkg-db-backup.timer
)

for unit in "${DISABLE_UNITS[@]}"; do
    if systemctl list-unit-files "${unit}" &>/dev/null; then
        systemctl disable --now "${unit}" 2>/dev/null || true
    fi
done

for unit in "${MASK_UNITS[@]}"; do
    if systemctl list-unit-files "${unit}" &>/dev/null; then
        systemctl disable --now "${unit}" 2>/dev/null || true
        systemctl mask "${unit}" 2>/dev/null || true
    fi
done

# ------------------------------------------------------------------------------
# Done
# ------------------------------------------------------------------------------
log "McOS-linux provisioning complete for user '${TARGET_USER}'!"
echo "Next steps:"
echo "  1. Install Rust & build mcos-launcher:"
echo "       cd mcos-launcher && ./build-and-install.sh"
echo "  2. Install your preferred game launcher (Prism Launcher, Official Launcher,"
echo "     Modrinth App, ATLauncher, MultiMC, or drop *.AppImage in ~/launchers/)."
echo "  3. (Optional) Connect to Wi-Fi: sudo mcos-wifi <SSID> [passphrase]"
echo "  4. Reboot into McOS-linux: sudo reboot"
