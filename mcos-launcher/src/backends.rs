use crate::config::{expand_tilde, launchers_dir, user_home, xdg_data_home, CustomLauncherConfig, LauncherConfig};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackendKind {
    PrismInstance,
    PrismApp,
    MultiMcInstance,
    MultiMcApp,
    Official,
    Modrinth,
    ATLauncher,
    CustomInstance,
    CustomLauncher,
    LocalApp,
}

impl BackendKind {
    pub fn category_name(self) -> &'static str {
        match self {
            Self::PrismInstance => "Prism Instance",
            Self::PrismApp => "Prism Launcher",
            Self::MultiMcInstance => "MultiMC Instance",
            Self::MultiMcApp => "MultiMC",
            Self::Official => "Official Launcher",
            Self::Modrinth => "Modrinth App",
            Self::ATLauncher => "ATLauncher",
            Self::CustomInstance => "Custom Instance",
            Self::CustomLauncher => "Custom Launcher",
            Self::LocalApp => "Local App/Script",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DetectedBackend {
    pub name: &'static str,
    pub available: bool,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct LaunchCommandSpec {
    pub command_argv: Vec<String>,
    pub work_dir: PathBuf,
    pub game_dir_hint: Option<PathBuf>,
    pub env: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct GameCard {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub backend_kind: BackendKind,
    pub loader_label: String,
    pub mc_version: Option<String>,
    pub badge: String,
    pub cta_label: &'static str,
    pub launchable: bool,
    pub launch_spec: Option<LaunchCommandSpec>,
    pub icon_path: Option<PathBuf>,
    pub status_note: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct MmcInstanceMeta {
    pub id: String,
    pub display_name: String,
    pub icon_key: Option<String>,
    pub mc_version: Option<String>,
    pub loader_label: String,
    pub game_dir: PathBuf,
    pub instance_dir: PathBuf,
}

#[derive(Debug, Clone)]
pub enum ResolvedExec {
    Native { path: PathBuf, argv: Vec<String> },
    Flatpak { app_id: String, argv: Vec<String> },
}

impl ResolvedExec {
    pub fn argv(&self) -> &[String] {
        match self {
            Self::Native { argv, .. } | Self::Flatpak { argv, .. } => argv,
        }
    }

    pub fn native_path(&self) -> Option<&Path> {
        match self {
            Self::Native { path, .. } => Some(path.as_path()),
            Self::Flatpak { .. } => None,
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Self::Native { path, .. } => path.display().to_string(),
            Self::Flatpak { app_id, .. } => format!("flatpak:{app_id}"),
        }
    }
}

pub fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub fn find_binary_in_path(names: &[&str]) -> Option<PathBuf> {
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    if let Some(paths) = std::env::var_os("PATH") {
        search_dirs.extend(std::env::split_paths(&paths));
    }
    search_dirs.push(PathBuf::from("/usr/bin"));
    search_dirs.push(PathBuf::from("/usr/local/bin"));

    for name in names {
        for dir in &search_dirs {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

pub fn find_local_appimage(needles: &[&str]) -> Option<PathBuf> {
    let dir = launchers_dir();
    let entries = fs::read_dir(dir).ok()?;
    let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    files.sort();
    for path in files {
        if !is_executable_file(&path) {
            continue;
        }
        let fname = path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if fname.ends_with(".appimage") && needles.iter().any(|n| fname.contains(n)) {
            return Some(path);
        }
    }
    None
}

pub fn is_flatpak_installed(app_id: &str) -> bool {
    let sys_app = Path::new("/var/lib/flatpak/app")
        .join(app_id)
        .join("current");
    if sys_app.exists() {
        return true;
    }
    let user_app = xdg_data_home()
        .join("flatpak")
        .join("app")
        .join(app_id)
        .join("current");
    if user_app.exists() {
        return true;
    }
    if find_binary_in_path(&["flatpak"]).is_some() {
        if let Ok(out) = Command::new("flatpak").args(["info", app_id]).output() {
            return out.status.success();
        }
    }
    false
}

/// Detect native, Flatpak, or `~/launchers/` AppImage installations for a standard launcher.
pub fn resolve_standard_launcher(
    bin_names: &[&str],
    extra_paths: &[&str],
    appimage_needles: &[&str],
    flatpak_id: &str,
) -> (Option<ResolvedExec>, Option<ResolvedExec>) {
    let native = find_binary_in_path(bin_names)
        .or_else(|| {
            extra_paths
                .iter()
                .map(PathBuf::from)
                .find(|p| is_executable_file(p))
        })
        .or_else(|| find_local_appimage(appimage_needles))
        .map(|p| ResolvedExec::Native {
            argv: vec![p.to_string_lossy().into_owned()],
            path: p,
        });

    let flatpak = if is_flatpak_installed(flatpak_id) {
        Some(ResolvedExec::Flatpak {
            app_id: flatpak_id.to_string(),
            argv: vec![
                "flatpak".to_string(),
                "run".to_string(),
                flatpak_id.to_string(),
            ],
        })
    } else {
        None
    };

    (native, flatpak)
}

/// Parse Prism Launcher / MultiMC `instance.cfg` and `mmc-pack.json` metadata.
pub fn parse_mmc_instance(instance_dir: &Path) -> Option<MmcInstanceMeta> {
    if !instance_dir.is_dir() {
        return None;
    }
    let id = instance_dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|s| !s.is_empty() && !s.starts_with('.'))?;

    let cfg_path = instance_dir.join("instance.cfg");
    let raw_cfg = fs::read_to_string(&cfg_path).ok()?;

    let mut display_name = None;
    let mut icon_key = None;
    for line in raw_cfg.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if key == "name" && !val.is_empty() {
                display_name = Some(val.to_string());
            } else if key == "iconKey" && !val.is_empty() {
                icon_key = Some(val.to_string());
            }
        }
    }

    let (mc_version, loader_label) = parse_mmc_pack_json(&instance_dir.join("mmc-pack.json"));

    let dot_mc = instance_dir.join(".minecraft");
    let plain_mc = instance_dir.join("minecraft");
    let game_dir = if dot_mc.is_dir() {
        dot_mc
    } else if plain_mc.is_dir() {
        plain_mc
    } else {
        instance_dir.to_path_buf()
    };

    Some(MmcInstanceMeta {
        display_name: display_name.unwrap_or_else(|| id.clone()),
        id,
        icon_key,
        mc_version,
        loader_label,
        game_dir,
        instance_dir: instance_dir.to_path_buf(),
    })
}

fn parse_mmc_pack_json(path: &Path) -> (Option<String>, String) {
    let Ok(raw) = fs::read_to_string(path) else {
        return (None, "Instance".to_string());
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return (None, "Instance".to_string());
    };
    let Some(components) = val.get("components").and_then(Value::as_array) else {
        return (None, "Instance".to_string());
    };

    let mut mc_ver: Option<String> = None;
    let mut loader: Option<&'static str> = None;

    for comp in components {
        let uid = comp.get("uid").and_then(Value::as_str).unwrap_or("");
        if uid == "net.minecraft" {
            mc_ver = comp
                .get("version")
                .and_then(Value::as_str)
                .map(String::from);
        } else if uid.contains("neoforge") {
            loader = Some("NeoForge");
        } else if uid.contains("minecraftforge") {
            loader = Some("Forge");
        } else if uid.contains("fabric-loader") {
            loader = Some("Fabric");
        } else if uid.contains("quilt-loader") {
            loader = Some("Quilt");
        }
    }

    let loader_label = loader
        .map(String::from)
        .unwrap_or_else(|| if mc_ver.is_some() { "Vanilla".to_string() } else { "Instance".to_string() });
    (mc_ver, loader_label)
}

pub fn find_instance_icon(root_dir: &Path, meta: &MmcInstanceMeta) -> Option<PathBuf> {
    let local_candidates = [
        meta.game_dir.join("icon.png"),
        meta.game_dir.join("pack.png"),
        meta.instance_dir.join("icon.png"),
        meta.instance_dir.join("pack.png"),
    ];
    for p in local_candidates {
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(ref key) = meta.icon_key {
        for ext in ["png", "jpg", "jpeg"] {
            let p = root_dir.join("icons").join(format!("{key}.{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

pub fn resolve_instances_subdir(base: &Path) -> PathBuf {
    let sub = base.join("instances");
    if sub.is_dir() {
        sub
    } else {
        base.to_path_buf()
    }
}

pub fn parse_custom_command_argv(command: &str) -> Vec<String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let direct_path = expand_tilde(Path::new(trimmed));
    if direct_path.exists() {
        return vec![direct_path.to_string_lossy().into_owned()];
    }
    let mut parts: Vec<String> = trimmed.split_whitespace().map(String::from).collect();
    if let Some(first) = parts.first_mut() {
        let expanded = expand_tilde(Path::new(first));
        if expanded != Path::new(first.as_str()) {
            *first = expanded.to_string_lossy().into_owned();
        }
    }
    parts
}

pub fn build_custom_launcher_cards(
    entry: &CustomLauncherConfig,
    seen_ids: &mut HashSet<String>,
    log: &mut Vec<String>,
) -> Vec<GameCard> {
    let mut cards = Vec::new();
    let base_argv = parse_custom_command_argv(&entry.command);
    if base_argv.is_empty() {
        log.push(format!("SKIPPED custom launcher '{}': empty command", entry.name));
        return cards;
    }

    let name_trimmed = entry.name.trim();
    let display_name = if name_trimmed.is_empty() {
        "Custom Launcher"
    } else {
        name_trimmed
    };

    let inst_root_opt = entry
        .instances_dir
        .as_ref()
        .map(|p| expand_tilde(p))
        .filter(|p| p.is_dir());

    if let Some(inst_root) = inst_root_opt {
        let scan_dir = resolve_instances_subdir(&inst_root);
        if let Ok(entries) = fs::read_dir(&scan_dir) {
            let mut dirs: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            dirs.sort();

            for inst_dir in dirs {
                let Some(folder_id) = inst_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .filter(|s| !s.is_empty() && !s.starts_with('.'))
                else {
                    continue;
                };

                let mmc_meta = parse_mmc_instance(&inst_dir);
                let title = mmc_meta
                    .as_ref()
                    .map(|m| m.display_name.clone())
                    .unwrap_or_else(|| folder_id.clone());
                let mc_ver = mmc_meta.as_ref().and_then(|m| m.mc_version.clone());
                let loader = mmc_meta
                    .as_ref()
                    .map(|m| m.loader_label.clone())
                    .unwrap_or_else(|| "Custom".to_string());

                let mut argv = base_argv.clone();
                let mut replaced = false;
                for arg in &entry.args {
                    if arg.contains("{instance}") {
                        argv.push(arg.replace("{instance}", &folder_id));
                        replaced = true;
                    } else {
                        argv.push(arg.clone());
                    }
                }
                if !replaced {
                    argv.push(folder_id.clone());
                }

                let game_dir_hint = entry
                    .game_dir_hint
                    .as_ref()
                    .map(|p| expand_tilde(p))
                    .or_else(|| mmc_meta.as_ref().map(|m| m.game_dir.clone()))
                    .or_else(|| Some(inst_dir.clone()));

                let icon_path = mmc_meta
                    .as_ref()
                    .and_then(|m| find_instance_icon(&inst_root, m));

                let mut card_id = format!("custom:{display_name}:{folder_id}");
                if !seen_ids.insert(card_id.clone()) {
                    card_id = format!("{card_id}-{}", cards.len());
                    seen_ids.insert(card_id.clone());
                }

                let subtitle = match (&mc_ver, loader.as_str()) {
                    (Some(v), l) => format!("{v} • {l} ({display_name})"),
                    (None, _) => display_name.to_string(),
                };
                let badge = loader.to_uppercase();

                cards.push(GameCard {
                    id: card_id.clone(),
                    title: title.clone(),
                    subtitle,
                    backend_kind: BackendKind::CustomInstance,
                    loader_label: loader,
                    mc_version: mc_ver,
                    badge,
                    cta_label: "PLAY",
                    launchable: true,
                    launch_spec: Some(LaunchCommandSpec {
                        command_argv: argv,
                        work_dir: inst_dir,
                        game_dir_hint,
                        env: entry.env.clone(),
                    }),
                    icon_path,
                    status_note: None,
                });
            }
        }
    }

    // Also expose manager / direct launch card for custom launcher (omitting `{instance}` flag if needed)
    let mut direct_args = Vec::new();
    let mut skip_next = false;
    for window_idx in 0..entry.args.len() {
        if skip_next {
            skip_next = false;
            continue;
        }
        let arg = &entry.args[window_idx];
        if arg.contains("{instance}") {
            continue;
        }
        if (arg == "--launch" || arg == "-l" || arg == "--instance")
            && entry
                .args
                .get(window_idx + 1)
                .is_some_and(|next| next.contains("{instance}"))
        {
            skip_next = true;
            continue;
        }
        direct_args.push(arg.clone());
    }

    let mut direct_argv = base_argv;
    direct_argv.extend(direct_args);

    let mut app_card_id = format!("custom-app:{display_name}");
    if !seen_ids.insert(app_card_id.clone()) {
        app_card_id = format!("{app_card_id}-{}", seen_ids.len());
        seen_ids.insert(app_card_id.clone());
    }

    let work_dir = entry
        .game_dir_hint
        .as_ref()
        .map(|p| expand_tilde(p))
        .filter(|p| p.is_dir())
        .unwrap_or_else(user_home);

    cards.push(GameCard {
        id: app_card_id.clone(),
        title: display_name.to_string(),
        subtitle: "Custom Launcher".to_string(),
        backend_kind: BackendKind::CustomLauncher,
        loader_label: "Custom".to_string(),
        mc_version: None,
        badge: "CUSTOM".to_string(),
        cta_label: "OPEN",
        launchable: true,
        launch_spec: Some(LaunchCommandSpec {
            command_argv: direct_argv,
            work_dir,
            game_dir_hint: entry.game_dir_hint.as_ref().map(|p| expand_tilde(p)),
            env: entry.env.clone(),
        }),
        icon_path: None,
        status_note: None,
    });

    log.push(format!("CUSTOM LAUNCHER: '{}' -> {} total cards added", display_name, cards.len()));
    cards
}

/// Inspect system availability for standard backends for Settings / Quick Action reporting.
pub fn probe_standard_backends(cfg: &LauncherConfig) -> Vec<DetectedBackend> {
    let (prism_nat, prism_fp) = resolve_standard_launcher(
        &["prismlauncher"],
        &["/usr/bin/prismlauncher", "/usr/local/bin/prismlauncher"],
        &["prism"],
        "org.prismlauncher.PrismLauncher",
    );
    let prism_exec = prism_nat.or(prism_fp);

    let (mmc_nat, mmc_fp) = resolve_standard_launcher(
        &["multimc", "MultiMC"],
        &["/usr/bin/multimc", "/opt/multimc/MultiMC"],
        &["multimc"],
        "org.multimc.MultiMC",
    );
    let mmc_exec = mmc_nat.or(mmc_fp);

    let (off_nat, off_fp) = resolve_standard_launcher(
        &["minecraft-launcher"],
        &["/usr/bin/minecraft-launcher", "/opt/minecraft-launcher/minecraft-launcher"],
        &["minecraft-launcher"],
        "com.mojang.Minecraft",
    );
    let off_exec = off_nat.or(off_fp);

    let (mod_nat, mod_fp) = resolve_standard_launcher(
        &["modrinth-app", "theseus"],
        &["/usr/bin/modrinth-app", "/usr/bin/theseus"],
        &["modrinth", "theseus"],
        "com.modrinth.ModrinthApp",
    );
    let mod_exec = mod_nat.or(mod_fp);

    let (atl_nat, atl_fp) = resolve_standard_launcher(
        &["atlauncher"],
        &["/usr/bin/atlauncher"],
        &["atlauncher"],
        "com.atlauncher.ATLauncher",
    );
    let atl_exec = atl_nat.or(atl_fp);

    vec![
        DetectedBackend {
            name: "Prism Launcher",
            available: prism_exec.is_some(),
            detail: prism_exec
                .map(|e| e.describe())
                .unwrap_or_else(|| "Not installed (APT / Flatpak / AppImage)".to_string()),
        },
        DetectedBackend {
            name: "MultiMC",
            available: mmc_exec.is_some(),
            detail: mmc_exec
                .map(|e| e.describe())
                .unwrap_or_else(|| "Not installed".to_string()),
        },
        DetectedBackend {
            name: "Official Launcher",
            available: off_exec.is_some(),
            detail: off_exec
                .map(|e| e.describe())
                .unwrap_or_else(|| "Not installed (DEB / Flatpak)".to_string()),
        },
        DetectedBackend {
            name: "Modrinth App",
            available: mod_exec.is_some(),
            detail: mod_exec
                .map(|e| e.describe())
                .unwrap_or_else(|| "Not installed (DEB / Flatpak / AppImage)".to_string()),
        },
        DetectedBackend {
            name: "ATLauncher",
            available: atl_exec.is_some(),
            detail: atl_exec
                .map(|e| e.describe())
                .unwrap_or_else(|| "Not installed (DEB / Flatpak / AppImage)".to_string()),
        },
        DetectedBackend {
            name: "Custom [[launchers]]",
            available: !cfg.launchers.is_empty(),
            detail: format!("{} configured", cfg.launchers.len()),
        },
    ]
}
