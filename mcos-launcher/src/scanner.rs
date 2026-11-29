use crate::backends::{
    build_custom_launcher_cards, find_instance_icon, is_executable_file, parse_mmc_instance,
    resolve_instances_subdir, resolve_standard_launcher, BackendKind, GameCard, LaunchCommandSpec,
    ResolvedExec,
};
use crate::config::{launchers_dir, user_home, xdg_data_home, LauncherConfig};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const SCAN_LOG_PATH: &str = "/tmp/mcos-scan.log";

#[derive(Clone, Copy)]
enum MmcFamily {
    Prism,
    MultiMc,
}

impl MmcFamily {
    fn id_prefix(self) -> &'static str {
        match self {
            Self::Prism => "prism",
            Self::MultiMc => "multimc",
        }
    }

    fn backend_label(self) -> &'static str {
        match self {
            Self::Prism => "Prism Launcher",
            Self::MultiMc => "MultiMC",
        }
    }

    fn instance_kind(self) -> BackendKind {
        match self {
            Self::Prism => BackendKind::PrismInstance,
            Self::MultiMc => BackendKind::MultiMcInstance,
        }
    }
}

fn scan_mmc_family_root(
    family: MmcFamily,
    root_dir: &Path,
    pass_dir_flag: bool,
    exec: Option<&ResolvedExec>,
    seen_dirs: &mut HashSet<PathBuf>,
    seen_ids: &mut HashSet<String>,
    cards: &mut Vec<GameCard>,
    log: &mut Vec<String>,
) {
    if !root_dir.is_dir() {
        return;
    }

    let instances_dir = resolve_instances_subdir(root_dir);
    let Ok(entries) = fs::read_dir(&instances_dir) else {
        return;
    };

    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();

    for inst_dir in dirs {
        let canon = fs::canonicalize(&inst_dir).unwrap_or_else(|_| inst_dir.clone());
        if !seen_dirs.insert(canon) {
            continue;
        }

        let Some(meta) = parse_mmc_instance(&inst_dir) else {
            continue;
        };

        let mut card_id = format!("{}:{}", family.id_prefix(), meta.id);
        if !seen_ids.insert(card_id.clone()) {
            card_id = format!("{card_id}-{}", cards.len());
            seen_ids.insert(card_id.clone());
        }

        let icon_path = find_instance_icon(root_dir, &meta);
        let subtitle = match (&meta.mc_version, meta.loader_label.as_str()) {
            (Some(v), l) => format!("{v} • {l} ({})", family.backend_label()),
            (None, l) => format!("{l} ({})", family.backend_label()),
        };
        let badge = meta.loader_label.to_uppercase();

        let (launchable, launch_spec, status_note) = if let Some(resolved) = exec {
            let mut argv = resolved.argv().to_vec();
            if pass_dir_flag && matches!(family, MmcFamily::Prism) {
                argv.push("--dir".to_string());
                argv.push(root_dir.to_string_lossy().into_owned());
            }
            argv.push("--launch".to_string());
            argv.push(meta.id.clone());

            (
                true,
                Some(LaunchCommandSpec {
                    command_argv: argv,
                    work_dir: meta.game_dir.clone(),
                    game_dir_hint: Some(meta.game_dir.clone()),
                    env: HashMap::new(),
                }),
                None,
            )
        } else {
            let note = format!(
                "Instance found at {}, but {} binary is not installed.",
                inst_dir.display(),
                family.backend_label()
            );
            (false, None, Some(note))
        };

        log.push(format!(
            "INSTANCE [{}]: '{}' id='{}' loader={} mc={:?} launchable={}",
            family.backend_label(),
            meta.display_name,
            meta.id,
            meta.loader_label,
            meta.mc_version,
            launchable
        ));

        cards.push(GameCard {
            id: card_id,
            title: meta.display_name,
            subtitle,
            backend_kind: family.instance_kind(),
            loader_label: meta.loader_label,
            mc_version: meta.mc_version,
            badge,
            cta_label: "PLAY",
            launchable,
            launch_spec,
            icon_path,
            status_note,
        });
    }
}

fn push_app_card(
    cards: &mut Vec<GameCard>,
    seen_ids: &mut HashSet<String>,
    id: &str,
    title: &str,
    subtitle: &str,
    backend_kind: BackendKind,
    badge: &str,
    exec: &ResolvedExec,
    work_dir: PathBuf,
    game_dir_hint: Option<PathBuf>,
    log: &mut Vec<String>,
) {
    let mut card_id = id.to_string();
    if !seen_ids.insert(card_id.clone()) {
        card_id = format!("{card_id}-{}", cards.len());
        seen_ids.insert(card_id.clone());
    }

    let final_work_dir = if work_dir.is_dir() {
        work_dir
    } else {
        user_home()
    };

    log.push(format!(
        "LAUNCHER APP: '{}' -> {} ({})",
        title,
        exec.describe(),
        badge
    ));

    cards.push(GameCard {
        id: card_id.clone(),
        title: title.to_string(),
        subtitle: subtitle.to_string(),
        backend_kind,
        loader_label: "Launcher".to_string(),
        mc_version: None,
        badge: badge.to_string(),
        cta_label: "OPEN",
        launchable: true,
        launch_spec: Some(LaunchCommandSpec {
            command_argv: exec.argv().to_vec(),
            work_dir: final_work_dir,
            game_dir_hint,
            env: HashMap::new(),
        }),
        icon_path: None,
        status_note: None,
    });
}

fn record_claimed_path(exec: Option<&ResolvedExec>, claimed: &mut HashSet<PathBuf>) {
    if let Some(p) = exec.and_then(ResolvedExec::native_path) {
        let canon = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        claimed.insert(canon);
    }
}

/// Discover all playable instances and installed launcher backends in clean console card order.
pub fn scan_all_cards(cfg: &LauncherConfig) -> Vec<GameCard> {
    let home = user_home();
    let data_home = xdg_data_home();
    let mut log_lines = vec!["McOS-linux Universal Launcher Scan".to_string()];

    let mut seen_dirs: HashSet<PathBuf> = HashSet::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut claimed_local_apps: HashSet<PathBuf> = HashSet::new();

    let mut instance_cards: Vec<GameCard> = Vec::new();
    let mut app_cards: Vec<GameCard> = Vec::new();

    // 1. Prism Launcher
    let (prism_native, prism_flatpak) = resolve_standard_launcher(
        &["prismlauncher"],
        &["/usr/bin/prismlauncher", "/usr/local/bin/prismlauncher"],
        &["prism"],
        "org.prismlauncher.PrismLauncher",
    );
    record_claimed_path(prism_native.as_ref(), &mut claimed_local_apps);

    let mut prism_roots: Vec<(PathBuf, bool, Option<&ResolvedExec>)> = Vec::new();
    if let Some(custom) = &cfg.prism_dir {
        let expanded = crate::config::expand_tilde(custom);
        prism_roots.push((
            expanded,
            true,
            prism_native.as_ref().or(prism_flatpak.as_ref()),
        ));
    }
    prism_roots.push((
        data_home.join("PrismLauncher"),
        false,
        prism_native.as_ref().or(prism_flatpak.as_ref()),
    ));
    prism_roots.push((
        home.join(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher"),
        false,
        prism_flatpak.as_ref().or(prism_native.as_ref()),
    ));

    for (root, pass_dir, exec) in prism_roots {
        scan_mmc_family_root(
            MmcFamily::Prism,
            &root,
            pass_dir,
            exec,
            &mut seen_dirs,
            &mut seen_ids,
            &mut instance_cards,
            &mut log_lines,
        );
    }

    if let Some(prism_exec) = prism_native.as_ref().or(prism_flatpak.as_ref()) {
        push_app_card(
            &mut app_cards,
            &mut seen_ids,
            "app:prism-launcher",
            "Prism Launcher",
            "Manage Mods & Accounts",
            BackendKind::PrismApp,
            "PRISM",
            prism_exec,
            home.clone(),
            None,
            &mut log_lines,
        );
    }

    // 2. MultiMC
    let (mmc_native, mmc_flatpak) = resolve_standard_launcher(
        &["multimc", "MultiMC"],
        &["/usr/bin/multimc", "/opt/multimc/MultiMC"],
        &["multimc"],
        "org.multimc.MultiMC",
    );
    record_claimed_path(mmc_native.as_ref(), &mut claimed_local_apps);

    let mmc_exec_any = mmc_native.as_ref().or(mmc_flatpak.as_ref());
    let mut mmc_roots: Vec<PathBuf> = Vec::new();
    if let Some(custom) = &cfg.multimc_dir {
        mmc_roots.push(crate::config::expand_tilde(custom));
    }
    mmc_roots.push(data_home.join("multimc"));
    mmc_roots.push(data_home.join("MultiMC"));
    mmc_roots.push(home.join("multimc"));

    for root in mmc_roots {
        scan_mmc_family_root(
            MmcFamily::MultiMc,
            &root,
            false,
            mmc_exec_any,
            &mut seen_dirs,
            &mut seen_ids,
            &mut instance_cards,
            &mut log_lines,
        );
    }

    if let Some(mmc_exec) = mmc_exec_any {
        push_app_card(
            &mut app_cards,
            &mut seen_ids,
            "app:multimc",
            "MultiMC",
            "Manage Instances & Accounts",
            BackendKind::MultiMcApp,
            "MULTIMC",
            mmc_exec,
            home.clone(),
            None,
            &mut log_lines,
        );
    }

    // 3. Official Minecraft Launcher
    let (off_native, off_flatpak) = resolve_standard_launcher(
        &["minecraft-launcher"],
        &[
            "/usr/bin/minecraft-launcher",
            "/opt/minecraft-launcher/minecraft-launcher",
        ],
        &["minecraft-launcher"],
        "com.mojang.Minecraft",
    );
    record_claimed_path(off_native.as_ref(), &mut claimed_local_apps);
    if let Some(off_exec) = off_native.as_ref().or(off_flatpak.as_ref()) {
        let game_hint = match off_exec {
            ResolvedExec::Flatpak { .. } => {
                home.join(".var/app/com.mojang.Minecraft/.minecraft")
            }
            ResolvedExec::Native { .. } => home.join(".minecraft"),
        };
        push_app_card(
            &mut app_cards,
            &mut seen_ids,
            "app:official-launcher",
            "Minecraft Launcher",
            "Official Launcher",
            BackendKind::Official,
            "OFFICIAL",
            off_exec,
            home.clone(),
            Some(game_hint),
            &mut log_lines,
        );
    }

    // 4. Modrinth App
    let (mod_native, mod_flatpak) = resolve_standard_launcher(
        &["modrinth-app", "theseus"],
        &["/usr/bin/modrinth-app", "/usr/bin/theseus"],
        &["modrinth", "theseus"],
        "com.modrinth.ModrinthApp",
    );
    record_claimed_path(mod_native.as_ref(), &mut claimed_local_apps);
    if let Some(mod_exec) = mod_native.as_ref().or(mod_flatpak.as_ref()) {
        let game_hint = [
            data_home.join("ModrinthApp"),
            home.join(".config/ModrinthApp"),
            home.join(".var/app/com.modrinth.ModrinthApp/data/ModrinthApp"),
        ]
        .into_iter()
        .find(|p| p.is_dir());
        push_app_card(
            &mut app_cards,
            &mut seen_ids,
            "app:modrinth",
            "Modrinth App",
            "Modrinth Launcher",
            BackendKind::Modrinth,
            "MODRINTH",
            mod_exec,
            home.clone(),
            game_hint,
            &mut log_lines,
        );
    }

    // 5. ATLauncher
    let (atl_native, atl_flatpak) = resolve_standard_launcher(
        &["atlauncher"],
        &["/usr/bin/atlauncher"],
        &["atlauncher"],
        "com.atlauncher.ATLauncher",
    );
    record_claimed_path(atl_native.as_ref(), &mut claimed_local_apps);
    if let Some(atl_exec) = atl_native.as_ref().or(atl_flatpak.as_ref()) {
        let game_hint = [
            data_home.join("atlauncher"),
            home.join(".var/app/com.atlauncher.ATLauncher/data/atlauncher"),
        ]
        .into_iter()
        .find(|p| p.is_dir());
        push_app_card(
            &mut app_cards,
            &mut seen_ids,
            "app:atlauncher",
            "ATLauncher",
            "Modpack & Instance Manager",
            BackendKind::ATLauncher,
            "ATLAUNCHER",
            atl_exec,
            home.clone(),
            game_hint,
            &mut log_lines,
        );
    }

    // 6. Custom `[[launchers]]` configured in config.toml
    for custom in &cfg.launchers {
        let built = build_custom_launcher_cards(custom, &mut seen_ids, &mut log_lines);
        for card in built {
            match card.backend_kind {
                BackendKind::CustomInstance => instance_cards.push(card),
                _ => app_cards.push(card),
            }
        }
    }

    // 7. Auto-scan executable *.AppImage and *.sh scripts in ~/launchers/
    let ldir = launchers_dir();
    if let Ok(entries) = fs::read_dir(&ldir) {
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();

        for path in paths {
            if !is_executable_file(&path) {
                continue;
            }
            let canon = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if claimed_local_apps.contains(&canon) {
                continue;
            }

            let fname = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let lower = fname.to_lowercase();
            let badge = if lower.ends_with(".appimage") {
                "APPIMAGE"
            } else if lower.ends_with(".sh") {
                "SCRIPT"
            } else {
                continue;
            };

            let title = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| fname.clone());

            let mut card_id = format!("local:{fname}");
            if !seen_ids.insert(card_id.clone()) {
                card_id = format!("{card_id}-{}", app_cards.len());
                seen_ids.insert(card_id.clone());
            }

            log_lines.push(format!("LOCAL APP: {} [{}]", path.display(), badge));

            app_cards.push(GameCard {
                id: card_id.clone(),
                title: title.clone(),
                subtitle: "~/launchers auto-detected".to_string(),
                backend_kind: BackendKind::LocalApp,
                loader_label: badge.to_string(),
                mc_version: None,
                badge: badge.to_string(),
                cta_label: "LAUNCH",
                launchable: true,
                launch_spec: Some(LaunchCommandSpec {
                    command_argv: vec![path.to_string_lossy().into_owned()],
                    work_dir: ldir.clone(),
                    game_dir_hint: None,
                    env: HashMap::new(),
                }),
                icon_path: None,
                status_note: None,
            });
        }
    }

    instance_cards.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
    let mut cards = instance_cards;
    cards.extend(app_cards);

    log_lines.push(format!("Total cards discovered: {}", cards.len()));
    let _ = fs::write(SCAN_LOG_PATH, log_lines.join("\n"));

    cards
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::parse_custom_command_argv;

    #[test]
    fn test_parse_custom_command_argv_flatpak() {
        let argv = parse_custom_command_argv("flatpak run org.prismlauncher.PrismLauncher");
        assert_eq!(
            argv,
            vec![
                "flatpak".to_string(),
                "run".to_string(),
                "org.prismlauncher.PrismLauncher".to_string()
            ]
        );
    }

    #[test]
    fn test_mmc_instance_parsing() {
        let tmp = std::env::temp_dir().join("mcos_test_mmc_inst");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join(".minecraft")).unwrap();
        fs::write(tmp.join("instance.cfg"), "name=Better Survival\niconKey=flame\n").unwrap();
        fs::write(
            tmp.join("mmc-pack.json"),
            r#"{"components":[{"uid":"net.minecraft","version":"1.20.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.15.11"}]}"#,
        )
        .unwrap();

        let meta = parse_mmc_instance(&tmp).expect("should parse instance");
        assert_eq!(meta.display_name, "Better Survival");
        assert_eq!(meta.icon_key.as_deref(), Some("flame"));
        assert_eq!(meta.mc_version.as_deref(), Some("1.20.1"));
        assert_eq!(meta.loader_label, "Fabric");
        assert_eq!(meta.game_dir, tmp.join(".minecraft"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
