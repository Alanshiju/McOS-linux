use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const LAUNCHER_LOG_PATH: &str = "/tmp/mcos-launcher.log";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomLauncherConfig {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub instances_dir: Option<PathBuf>,
    #[serde(default)]
    pub game_dir_hint: Option<PathBuf>,
    #[serde(default)]
    pub env: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LauncherConfig {
    #[serde(default = "default_true")]
    pub enable_overlay: bool,
    #[serde(default)]
    pub disable_glthread: bool,
    #[serde(default = "default_true")]
    pub enable_gamemode: bool,
    #[serde(default = "default_true")]
    pub auto_backup: bool,
    #[serde(default = "default_bottom_safe_margin")]
    pub bottom_safe_margin_pct: f32,
    #[serde(default)]
    pub prism_dir: Option<PathBuf>,
    #[serde(default)]
    pub multimc_dir: Option<PathBuf>,
    #[serde(default)]
    pub custom_env: HashMap<String, String>,
    #[serde(default)]
    pub launchers: Vec<CustomLauncherConfig>,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            enable_overlay: true,
            disable_glthread: false,
            enable_gamemode: true,
            auto_backup: true,
            bottom_safe_margin_pct: default_bottom_safe_margin(),
            prism_dir: None,
            multimc_dir: None,
            custom_env: HashMap::new(),
            launchers: Vec::new(),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_bottom_safe_margin() -> f32 {
    0.25_f32
}

pub fn user_home() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn xdg_config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| user_home().join(".config"))
}

pub fn xdg_data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| user_home().join(".local").join("share"))
}

pub fn launchers_dir() -> PathBuf {
    user_home().join("launchers")
}

pub fn covers_dir() -> PathBuf {
    xdg_config_home().join("mcos").join("covers")
}

pub fn profiles_dir() -> PathBuf {
    xdg_config_home().join("mcos").join("profiles")
}

pub fn expand_tilde(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw == "~" {
        return user_home();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return user_home().join(rest);
    }
    path.to_path_buf()
}

pub fn sanitize_id(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub fn log_launcher_err(msg: &str) {
    if let Ok(mut f) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(LAUNCHER_LOG_PATH)
    {
        let _ = writeln!(f, "{msg}");
    }
}

impl LauncherConfig {
    pub fn config_path() -> PathBuf {
        xdg_config_home().join("mcos").join("config.toml")
    }

    pub fn load_or_create() -> Self {
        let path = Self::config_path();
        if let Ok(raw) = fs::read_to_string(&path) {
            match toml::from_str::<LauncherConfig>(&raw) {
                Ok(mut cfg) => {
                    cfg.bottom_safe_margin_pct =
                        cfg.bottom_safe_margin_pct.clamp(0.0_f32, 0.40_f32);
                    return cfg;
                }
                Err(e) => {
                    log_launcher_err(&format!(
                        "[config] Failed to parse {}: {e}",
                        path.display()
                    ));
                }
            }
        }

        let default_cfg = Self::default();
        let _ = default_cfg.save();
        default_cfg
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                let msg = format!("Failed to create {}: {e}", parent.display());
                log_launcher_err(&format!("[config] {msg}"));
                return Err(msg);
            }
        }
        let serialized = match toml::to_string_pretty(self) {
            Ok(s) => s,
            Err(e) => {
                let msg = format!("Failed to serialize config: {e}");
                log_launcher_err(&format!("[config] {msg}"));
                return Err(msg);
            }
        };
        let tmp_path = path.with_extension("toml.tmp");
        if let Err(e) = fs::write(&tmp_path, serialized) {
            let msg = format!("Failed to write {}: {e}", tmp_path.display());
            log_launcher_err(&format!("[config] {msg}"));
            return Err(msg);
        }
        if let Err(e) = fs::rename(&tmp_path, &path) {
            let msg = format!(
                "Failed to rename {} -> {}: {e}",
                tmp_path.display(),
                path.display()
            );
            log_launcher_err(&format!("[config] {msg}"));
            return Err(msg);
        }
        Ok(())
    }
}

/// Per-card performance & session overrides stored cleanly under
/// `~/.config/mcos/profiles/<sanitized_id>.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CardProfile {
    #[serde(default)]
    pub mangohud: Option<bool>,
    #[serde(default)]
    pub disable_glthread: Option<bool>,
    #[serde(default)]
    pub gamemode: Option<bool>,
    #[serde(default)]
    pub auto_backup: Option<bool>,
    #[serde(default)]
    pub extra_env: HashMap<String, String>,
}

impl CardProfile {
    pub fn path_for(card_id: &str) -> PathBuf {
        let safe = sanitize_id(card_id);
        profiles_dir().join(format!("{safe}.toml"))
    }

    pub fn is_empty(&self) -> bool {
        self.mangohud.is_none()
            && self.disable_glthread.is_none()
            && self.gamemode.is_none()
            && self.auto_backup.is_none()
            && self.extra_env.is_empty()
    }

    pub fn load(card_id: &str) -> Self {
        let path = Self::path_for(card_id);
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        toml::from_str::<CardProfile>(&raw).unwrap_or_default()
    }

    pub fn save(&self, card_id: &str) -> Result<(), String> {
        let path = Self::path_for(card_id);
        if self.is_empty() {
            if path.exists() {
                fs::remove_file(&path)
                    .map_err(|e| format!("Failed to remove {}: {e}", path.display()))?;
            }
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
        }
        let serialized = toml::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize card profile: {e}"))?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, serialized)
            .map_err(|e| format!("Failed to write {}: {e}", tmp.display()))?;
        fs::rename(&tmp, &path)
            .map_err(|e| format!("Failed to rename {}: {e}", path.display()))?;
        Ok(())
    }
}

/// Write top-left safe MangoHud.conf so hardware telemetry never overlaps bottom screen margins.
pub fn sync_mangohud_config() -> Result<(), String> {
    let dir = xdg_config_home().join("MangoHud");
    fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create {}: {e}", dir.display()))?;
    let conf_path = dir.join("MangoHud.conf");
    let content = "\
position=top-left
fps
cpu_temp
gpu_temp
ram
vram
toggle_hud=Shift_R+F12
font_size=18
background_alpha=0.45
";
    fs::write(&conf_path, content)
        .map_err(|e| format!("Failed to write {}: {e}", conf_path.display()))
}
