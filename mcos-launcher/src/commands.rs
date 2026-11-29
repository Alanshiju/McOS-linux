use crate::backends::probe_standard_backends;
use crate::config::LauncherConfig;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;

#[derive(Debug, Clone)]
pub struct QuickStatus {
    pub ssh_active: bool,
    pub ipv4_addr: String,
    pub gpu_temp_c: Option<f32>,
    pub gpu_pwm: Option<u8>,
    pub gpu_fan_supported: bool,
}

impl Default for QuickStatus {
    fn default() -> Self {
        Self {
            ssh_active: false,
            ipv4_addr: "No IP".to_string(),
            gpu_temp_c: None,
            gpu_pwm: None,
            gpu_fan_supported: false,
        }
    }
}

impl QuickStatus {
    pub fn poll() -> Self {
        let ssh_active =
            is_service_active("ssh") || is_service_active("sshd") || is_service_active("ssh.socket");
        let ipv4_addr = read_local_ipv4();
        let (gpu_temp_c, gpu_pwm, gpu_fan_supported) = read_amdgpu_hwmon();
        Self {
            ssh_active,
            ipv4_addr,
            gpu_temp_c,
            gpu_pwm,
            gpu_fan_supported,
        }
    }
}

fn is_service_active(unit: &str) -> bool {
    Command::new("systemctl")
        .args(["is-active", "--quiet", unit])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn read_local_ipv4() -> String {
    let Ok(out) = Command::new("ip").args(["-4", "-br", "addr"]).output() else {
        return "No IP".to_string();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 3 && cols[0] != "lo" && cols[1] == "UP" {
            let ip_cidr = cols[2];
            let ip = ip_cidr.split('/').next().unwrap_or(ip_cidr);
            return ip.to_string();
        }
    }
    "No IP".to_string()
}

fn find_amdgpu_hwmon_dir() -> Option<PathBuf> {
    let drm = fs::read_dir("/sys/class/drm").ok()?;
    for card in drm.flatten() {
        let hwmon_root = card.path().join("device").join("hwmon");
        let Ok(hwmons) = fs::read_dir(hwmon_root) else {
            continue;
        };
        for hm in hwmons.flatten() {
            let name = fs::read_to_string(hm.path().join("name")).unwrap_or_default();
            if name.trim() == "amdgpu" {
                return Some(hm.path());
            }
        }
    }
    None
}

fn read_amdgpu_hwmon() -> (Option<f32>, Option<u8>, bool) {
    let Some(dir) = find_amdgpu_hwmon_dir() else {
        return (None, None, false);
    };
    let temp_c = fs::read_to_string(dir.join("temp1_input"))
        .ok()
        .and_then(|s| s.trim().parse::<f32>().ok())
        .map(|m| m / 1000.0_f32);
    let pwm = fs::read_to_string(dir.join("pwm1"))
        .ok()
        .and_then(|s| s.trim().parse::<u8>().ok());
    let supported = dir.join("pwm1_enable").exists() && dir.join("pwm1").exists();
    (temp_c, pwm, supported)
}

/// Read `/sys/class/drm/card*/device/hwmon/hwmon*/pwm1_enable` (`1` = curve, `2` = auto).
pub fn read_gpu_fan_curve_active() -> bool {
    if let Some(dir) = find_amdgpu_hwmon_dir() {
        if let Ok(raw) = fs::read_to_string(dir.join("pwm1_enable")) {
            let trimmed = raw.trim();
            if trimmed == "1" {
                return true;
            }
            if trimmed == "2" {
                return false;
            }
        }
    }
    is_service_active("mcos-fand")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickAction {
    ResetNetSsh,
    ToggleSsh(bool),
    KillStuckGame,
    CheckRamZram,
    GpuFanStatus,
    CheckLaunchers,
    InstallPrism,
}

#[derive(Debug, Clone)]
pub enum ConsoleMsg {
    Line(String),
    Finished(i32),
}

fn augmented_path() -> String {
    let base = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_string());
    format!("/usr/sbin:/sbin:{base}")
}

fn stream_command(
    program: &str,
    args: &[&str],
    tx: &Sender<ConsoleMsg>,
    ctx: &eframe::egui::Context,
) -> i32 {
    let mut child = match Command::new(program)
        .args(args)
        .env("PATH", augmented_path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = tx.send(ConsoleMsg::Line(format!("Failed to execute {program}: {e}")));
            ctx.request_repaint();
            return -1;
        }
    };

    let stderr_handle = child.stderr.take().map(|err| {
        let tx_err = tx.clone();
        let ctx_err = ctx.clone();
        std::thread::spawn(move || {
            let reader = BufReader::new(err);
            for line in reader.lines().map_while(Result::ok) {
                let _ = tx_err.send(ConsoleMsg::Line(format!("[stderr] {line}")));
                ctx_err.request_repaint();
            }
        })
    });

    if let Some(out) = child.stdout.take() {
        let reader = BufReader::new(out);
        for line in reader.lines().map_while(Result::ok) {
            let _ = tx.send(ConsoleMsg::Line(line));
            ctx.request_repaint();
        }
    }

    if let Some(h) = stderr_handle {
        let _ = h.join();
    }

    match child.wait() {
        Ok(status) => status.code().unwrap_or(-1),
        Err(e) => {
            let _ = tx.send(ConsoleMsg::Line(format!("Wait failed for {program}: {e}")));
            ctx.request_repaint();
            -1
        }
    }
}

pub fn execute_quick_action_streaming(
    action: QuickAction,
    cfg: &LauncherConfig,
    tx: &Sender<ConsoleMsg>,
    ctx: &eframe::egui::Context,
) {
    let code = match action {
        QuickAction::ResetNetSsh => {
            stream_command("sudo", &["-n", "/usr/local/bin/mcos-net-reset"], tx, ctx)
        }
        QuickAction::ToggleSsh(currently_active) => {
            let subcmd = if currently_active { "ssh-stop" } else { "ssh-start" };
            stream_command(
                "sudo",
                &["-n", "/usr/local/bin/mcos-sysctl-action", subcmd],
                tx,
                ctx,
            )
        }
        QuickAction::KillStuckGame => {
            let pattern = "net\\.minecraft|cpw\\.mods|fml\\.loading|org\\.lwjgl";
            let code = stream_command("pkill", &["-9", "-f", pattern], tx, ctx);
            if code == 0 {
                let _ = tx.send(ConsoleMsg::Line(
                    "Killed stuck game JVM process(es).".to_string(),
                ));
            } else {
                let _ = tx.send(ConsoleMsg::Line(
                    "No matching active game JVM found.".to_string(),
                ));
            }
            ctx.request_repaint();
            0
        }
        QuickAction::CheckRamZram => {
            let c1 = stream_command("free", &["-h"], tx, ctx);
            let zram_bin = if Path::new("/usr/sbin/zramctl").is_file() {
                "/usr/sbin/zramctl"
            } else if Path::new("/sbin/zramctl").is_file() {
                "/sbin/zramctl"
            } else {
                "zramctl"
            };
            let c2 = stream_command(zram_bin, &[], tx, ctx);
            if c1 != 0 { c1 } else { c2 }
        }
        QuickAction::GpuFanStatus => {
            stream_command("sudo", &["-n", "/usr/local/bin/mcos-gpu-fan"], tx, ctx)
        }
        QuickAction::CheckLaunchers => {
            let _ = tx.send(ConsoleMsg::Line("=== Backend Detection ===".to_string()));
            for b in probe_standard_backends(cfg) {
                let mark = if b.available { "READY" } else { "MISSING" };
                let _ = tx.send(ConsoleMsg::Line(format!(
                    "[{mark}] {}: {}",
                    b.name, b.detail
                )));
            }
            let _ = tx.send(ConsoleMsg::Line(
                "=== Checking APT / Flatpak Availability ===".to_string(),
            ));
            let c1 = stream_command(
                "bash",
                &[
                    "-lc",
                    "echo \"apt prismlauncher: $(apt-cache policy prismlauncher 2>/dev/null | head -n 2 | tr '\\n' ' ')\"; \
                     if command -v flatpak >/dev/null 2>&1; then \
                         echo \"flatpak: $(flatpak --version)\"; \
                         flatpak list --app --columns=application,version 2>/dev/null || true; \
                     else \
                         echo \"flatpak: not installed\"; \
                     fi; \
                     mkdir -p \"$HOME/launchers\"; ls -la \"$HOME/launchers\"",
                ],
                tx,
                ctx,
            );
            if let Ok(scan_log) = fs::read_to_string("/tmp/mcos-scan.log") {
                let _ = tx.send(ConsoleMsg::Line("--- /tmp/mcos-scan.log ---".to_string()));
                for line in scan_log.lines() {
                    let _ = tx.send(ConsoleMsg::Line(line.to_string()));
                }
            }
            ctx.request_repaint();
            c1
        }
        QuickAction::InstallPrism => {
            stream_command(
                "bash",
                &[
                    "-lc",
                    "if command -v prismlauncher >/dev/null 2>&1; then \
                         echo \"Prism Launcher already installed: $(command -v prismlauncher)\"; \
                     elif command -v flatpak >/dev/null 2>&1; then \
                         echo \"Installing Prism Launcher via Flatpak (Flathub)...\"; \
                         flatpak remote-add --if-not-exists --user flathub https://dl.flathub.org/repo/flathub.flatpakrepo && \
                         flatpak install -y --user flathub org.prismlauncher.PrismLauncher; \
                     else \
                         echo \"Flatpak is not installed on this system.\"; \
                         echo \"Option A: Run 'sudo ./setup-mcos.sh --install-prism' from the McOS-linux directory.\"; \
                         echo \"Option B: Drop PrismLauncher*.AppImage into $HOME/launchers/ and chmod +x it.\"; \
                         exit 1; \
                     fi",
                ],
                tx,
                ctx,
            )
        }
    };
    let _ = tx.send(ConsoleMsg::Finished(code));
    ctx.request_repaint();
}

pub fn execute_shell_streaming(
    user_cmd: &str,
    tx: &Sender<ConsoleMsg>,
    ctx: &eframe::egui::Context,
) {
    let code = stream_command("bash", &["-lc", user_cmd], tx, ctx);
    let _ = tx.send(ConsoleMsg::Finished(code));
    ctx.request_repaint();
}
