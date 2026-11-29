use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct SystemStats {
    pub ram_avail_mb: u64,
    pub cpu_temp_c: Option<f32>,
    pub gpu_temp_c: Option<f32>,
    pub cpu_usage_pct: Option<u8>,
    pub net_status: String,
    prev_cpu_total: u64,
    prev_cpu_idle: u64,
}

impl Default for SystemStats {
    fn default() -> Self {
        Self {
            ram_avail_mb: 0,
            cpu_temp_c: None,
            gpu_temp_c: None,
            cpu_usage_pct: None,
            net_status: "OFFLINE".to_string(),
            prev_cpu_total: 0,
            prev_cpu_idle: 0,
        }
    }
}

impl SystemStats {
    pub fn poll(&mut self) {
        self.ram_avail_mb = read_mem_avail_mb();
        self.cpu_temp_c = read_cpu_temp();
        self.gpu_temp_c = read_gpu_temp();
        self.net_status = read_net_status();

        if let Some((total, idle)) = read_proc_stat_cpu() {
            if self.prev_cpu_total > 0 && total > self.prev_cpu_total {
                let dt = total.saturating_sub(self.prev_cpu_total);
                let di = idle.saturating_sub(self.prev_cpu_idle);
                let busy = dt.saturating_sub(di);
                let pct = ((busy * 100) / dt.max(1)).min(100) as u8;
                self.cpu_usage_pct = Some(pct);
            }
            self.prev_cpu_total = total;
            self.prev_cpu_idle = idle;
        }
    }
}

fn read_mem_avail_mb() -> u64 {
    let Ok(raw) = fs::read_to_string("/proc/meminfo") else {
        return 0;
    };
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("MemAvailable:") {
            return parse_kb(rest) / 1024;
        }
    }
    0
}

fn parse_kb(s: &str) -> u64 {
    s.split_whitespace()
        .next()
        .and_then(|n| n.parse::<u64>().ok())
        .unwrap_or(0)
}

fn read_gpu_temp() -> Option<f32> {
    let drm = fs::read_dir("/sys/class/drm").ok()?;
    let mut fallback: Option<f32> = None;
    for card in drm.flatten() {
        let hwmon_root = card.path().join("device").join("hwmon");
        let Ok(hwmons) = fs::read_dir(hwmon_root) else {
            continue;
        };
        for hm in hwmons.flatten() {
            let name = fs::read_to_string(hm.path().join("name"))
                .unwrap_or_default()
                .trim()
                .to_lowercase();
            let Some(milli_c) = fs::read_to_string(hm.path().join("temp1_input"))
                .ok()
                .and_then(|s| s.trim().parse::<f32>().ok())
                .filter(|m| *m > 0.0_f32)
            else {
                continue;
            };
            let temp = milli_c / 1000.0_f32;
            if name == "amdgpu" || name == "radeon" {
                return Some(temp);
            }
            if fallback.is_none() {
                fallback = Some(temp);
            }
        }
    }
    fallback
}

fn read_cpu_temp() -> Option<f32> {
    let mut max_cpu_temp: Option<f32> = None;

    if let Ok(entries) = fs::read_dir("/sys/class/hwmon") {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = fs::read_to_string(path.join("name"))
                .unwrap_or_default()
                .trim()
                .to_lowercase();
            if name == "coretemp"
                || name == "k10temp"
                || name == "zenpower"
                || name == "zenpower3"
                || name == "x86_pkg_temp"
            {
                if let Some(t) = read_max_hwmon_temp(&path) {
                    max_cpu_temp = Some(max_cpu_temp.map_or(t, |m| m.max(t)));
                }
            }
        }
    }

    if max_cpu_temp.is_some() {
        return max_cpu_temp;
    }

    let mut max_zone_temp: Option<f32> = None;
    if let Ok(entries) = fs::read_dir("/sys/class/thermal") {
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            if file_name.to_string_lossy().starts_with("thermal_zone") {
                if let Ok(temp_raw) = fs::read_to_string(entry.path().join("temp")) {
                    if let Ok(milli_c) = temp_raw.trim().parse::<f32>() {
                        if milli_c > 0.0_f32 {
                            let c = milli_c / 1000.0_f32;
                            max_zone_temp = Some(max_zone_temp.map_or(c, |m| m.max(c)));
                        }
                    }
                }
            }
        }
    }

    max_zone_temp
}

fn read_max_hwmon_temp(hwmon_dir: &Path) -> Option<f32> {
    let entries = fs::read_dir(hwmon_dir).ok()?;
    let mut max_temp: Option<f32> = None;
    for entry in entries.flatten() {
        let fname = entry.file_name();
        let s = fname.to_string_lossy();
        if s.starts_with("temp") && s.ends_with("_input") {
            if let Ok(raw) = fs::read_to_string(entry.path()) {
                if let Ok(milli_c) = raw.trim().parse::<f32>() {
                    if milli_c > 0.0_f32 {
                        let c = milli_c / 1000.0_f32;
                        max_temp = Some(max_temp.map_or(c, |m| m.max(c)));
                    }
                }
            }
        }
    }
    max_temp
}

fn read_proc_stat_cpu() -> Option<(u64, u64)> {
    let raw = fs::read_to_string("/proc/stat").ok()?;
    let line = raw.lines().find(|l| l.starts_with("cpu "))?;
    let vals: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|v| v.parse::<u64>().ok())
        .collect();
    if vals.len() < 4 {
        return None;
    }
    let idle = vals[3] + vals.get(4).copied().unwrap_or(0);
    let total: u64 = vals.iter().sum();
    Some((total, idle))
}

fn read_net_status() -> String {
    let net_dir = Path::new("/sys/class/net");
    let Ok(entries) = fs::read_dir(net_dir) else {
        return "OFFLINE".to_string();
    };

    let mut wifi_up = false;
    let mut eth_up = false;

    for entry in entries.flatten() {
        let iface = entry.file_name().to_string_lossy().into_owned();
        if iface == "lo" {
            continue;
        }
        let state = fs::read_to_string(entry.path().join("operstate"))
            .unwrap_or_default()
            .trim()
            .to_string();
        if state == "up" {
            if iface.starts_with("wl") {
                wifi_up = true;
            } else if iface.starts_with("en") || iface.starts_with("eth") {
                eth_up = true;
            }
        }
    }

    match (eth_up, wifi_up) {
        (true, true) => "ETH + WIFI".to_string(),
        (true, false) => "ETH: UP".to_string(),
        (false, true) => "WIFI: UP".to_string(),
        (false, false) => "OFFLINE".to_string(),
    }
}
