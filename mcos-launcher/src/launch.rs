use crate::backends::{BackendKind, GameCard, LaunchCommandSpec};
use crate::config::{sanitize_id, sync_mangohud_config, user_home, CardProfile, LauncherConfig};
use std::collections::BTreeMap;
use std::fs;
use std::process::Command;

const HANDOFF_SCRIPT: &str = "/tmp/mcos-launch.sh";
const SESSION_LOG: &str = "/tmp/mcos-session.log";
const LAST_ERROR_LOG: &str = "/tmp/mcos-last-error.log";
const LAST_CRASH_TXT: &str = "/tmp/mcos-last-crash.txt";
const LAST_CRASH_PREV_TXT: &str = "/tmp/mcos-last-crash.prev.txt";

pub fn read_and_archive_last_crash() -> Option<String> {
    let raw = fs::read_to_string(LAST_CRASH_TXT).ok()?;
    let _ = fs::rename(LAST_CRASH_TXT, LAST_CRASH_PREV_TXT);
    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

pub fn read_and_clear_last_error() -> Option<String> {
    let raw = fs::read_to_string(LAST_ERROR_LOG).ok()?;
    let _ = fs::remove_file(LAST_ERROR_LOG);
    let last_non_trace = raw
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("+ "));
    let fallback = raw.lines().rev().map(str::trim).find(|l| !l.is_empty());
    last_non_trace.or(fallback).map(String::from)
}

fn is_valid_env_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn shell_quote(s: &str) -> String {
    let escaped = s.replace('\'', "'\\''");
    format!("'{escaped}'")
}

/// Launch any discovered launcher/instance card in Zero-Overhead mode via
/// `/tmp/mcos-launch.sh` (`exit 42` hands control back to `~/.xinitrc`).
pub fn launch_card(cfg: &LauncherConfig, card: &GameCard) -> Result<(), String> {
    if !card.launchable {
        return Err(card.status_note.clone().unwrap_or_else(|| {
            format!("'{}' is missing its launcher executable.", card.title)
        }));
    }
    let spec: &LaunchCommandSpec = card
        .launch_spec
        .as_ref()
        .ok_or_else(|| format!("No launch specification available for '{}'.", card.title))?;
    if spec.command_argv.is_empty() {
        return Err(format!("Empty launch command for '{}'.", card.title));
    }

    let profile = CardProfile::load(&card.id);
    let effective_overlay = profile.mangohud.unwrap_or(cfg.enable_overlay);
    let effective_disable_glthread = profile.disable_glthread.unwrap_or(cfg.disable_glthread);
    let effective_gamemode = profile.gamemode.unwrap_or(cfg.enable_gamemode);
    let effective_backup = profile.auto_backup.unwrap_or(cfg.auto_backup);

    if effective_overlay {
        let _ = sync_mangohud_config();
    }

    let mut env_map: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in &cfg.custom_env {
        if is_valid_env_key(k) {
            env_map.insert(k.clone(), v.clone());
        }
    }
    for (k, v) in &spec.env {
        if is_valid_env_key(k) {
            env_map.insert(k.clone(), v.clone());
        }
    }
    for (k, v) in &profile.extra_env {
        if is_valid_env_key(k) {
            env_map.insert(k.clone(), v.clone());
        }
    }
    if effective_disable_glthread {
        env_map.insert("mesa_glthread".to_string(), "false".to_string());
    }

    let is_flatpak = spec
        .command_argv
        .first()
        .is_some_and(|p| p == "flatpak" || p.ends_with("/flatpak"));
    if is_flatpak && effective_overlay {
        env_map.insert("MANGOHUD".to_string(), "1".to_string());
    }

    let mut env_exports = String::new();
    for (k, v) in &env_map {
        env_exports.push_str(&format!("export {k}={}\n", shell_quote(v)));
    }

    let work_dir = if spec.work_dir.is_dir() {
        spec.work_dir.clone()
    } else {
        user_home()
    };
    let game_dir_str = spec
        .game_dir_hint
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();

    let quoted_argv: Vec<String> = spec.command_argv.iter().map(|a| shell_quote(a)).collect();
    let argv_array_literal = quoted_argv.join(" ");
    let san_id = sanitize_id(&card.id);
    let use_host_mangohud = if effective_overlay && !is_flatpak {
        "1"
    } else {
        "0"
    };
    let use_gamemode = if effective_gamemode { "1" } else { "0" };
    let auto_backup_flag = if effective_backup { "1" } else { "0" };
    let note = format!(
        "card={} backend={} overlay={} glthread_off={} gamemode={} backup={}",
        san_id,
        BackendKind::category_name(card.backend_kind),
        effective_overlay,
        effective_disable_glthread,
        effective_gamemode,
        effective_backup
    );

    let script = format!(
        "#!/usr/bin/env bash\n\
         set -e\n\
         exec > {session_log} 2>&1\n\
         # {note}\n\
         export MALLOC_ARENA_MAX=2\n\
         {env_exports}\
         WORK_DIR={work_dir}\n\
         GAME_DIR={game_dir}\n\
         SAN_ID={san_id}\n\
         USE_HOST_MANGOHUD={use_host_mangohud}\n\
         USE_GAMEMODE={use_gamemode}\n\
         AUTO_BACKUP={auto_backup_flag}\n\
         EXIT_CODE=1\n\
         sync\n\
         sudo -n /usr/local/bin/mcos-drop-caches >/dev/null 2>&1 || sudo -n /usr/local/bin/mcos-sysctl-action drop-caches >/dev/null 2>&1 || true\n\
         sudo -n /usr/local/bin/mcos-gpu-fan curve >/dev/null 2>&1 || true\n\
         sudo -n /usr/bin/systemctl stop mcos-net-watch.service >/dev/null 2>&1 || true\n\
         cleanup() {{\n\
             sudo -n /usr/local/bin/mcos-gpu-fan auto >/dev/null 2>&1 || true\n\
             sudo -n /usr/bin/systemctl start mcos-net-watch.service >/dev/null 2>&1 || true\n\
             if [ \"$AUTO_BACKUP\" = \"1\" ] && [ \"$EXIT_CODE\" -eq 0 ] && [ -n \"$GAME_DIR\" ] && [ -d \"$GAME_DIR/saves\" ] && [ -n \"$(ls -A \"$GAME_DIR/saves\" 2>/dev/null)\" ] && command -v zstd >/dev/null 2>&1; then\n\
                 mkdir -p \"$HOME/backups\"\n\
                 tar -I 'zstd -T1 -3' -cf \"$HOME/backups/${{SAN_ID}}-$(date +%Y%m%d-%H%M%S).tar.zst\" -C \"$GAME_DIR\" saves 2>/dev/null || true\n\
                 ls -1t \"$HOME/backups/${{SAN_ID}}-\"*.tar.zst 2>/dev/null | tail -n +4 | xargs -r rm -f || true\n\
             fi\n\
         }}\n\
         trap cleanup EXIT\n\
         CMD=({argv_array})\n\
         if [ \"$USE_HOST_MANGOHUD\" = \"1\" ] && command -v mangohud >/dev/null 2>&1; then\n\
             CMD=(mangohud --dlsym \"${{CMD[@]}}\")\n\
         fi\n\
         if [ \"$USE_GAMEMODE\" = \"1\" ] && command -v gamemoderun >/dev/null 2>&1; then\n\
             CMD=(gamemoderun \"${{CMD[@]}}\")\n\
         fi\n\
         if command -v ionice >/dev/null 2>&1; then\n\
             CMD=(ionice -c 2 -n 0 \"${{CMD[@]}}\")\n\
         fi\n\
         cd \"$WORK_DIR\"\n\
         set +e\n\
         \"${{CMD[@]}}\"\n\
         EXIT_CODE=$?\n\
         set -e\n\
         if [ \"$EXIT_CODE\" -ne 0 ]; then\n\
             LOG_BASE=\"$GAME_DIR\"\n\
             [ -z \"$LOG_BASE\" ] && LOG_BASE=\"$WORK_DIR\"\n\
             NEWEST_CRASH=\"\"\n\
             if [ -d \"$LOG_BASE/crash-reports\" ]; then\n\
                 NEWEST_CRASH=$(ls -1t \"$LOG_BASE/crash-reports\"/*.txt 2>/dev/null | head -n 1 || true)\n\
             fi\n\
             if [ -n \"$NEWEST_CRASH\" ] && [ -f \"$NEWEST_CRASH\" ]; then\n\
                 {{\n\
                     printf '=== Crash Report: %s (exit %s) ===\\n' \"$(basename \"$NEWEST_CRASH\")\" \"$EXIT_CODE\"\n\
                     cat \"$NEWEST_CRASH\"\n\
                 }} > {crash_txt}\n\
             elif [ -f \"$LOG_BASE/logs/latest.log\" ]; then\n\
                 {{\n\
                     printf '=== Tail of logs/latest.log (exit %s) ===\\n' \"$EXIT_CODE\"\n\
                     tail -n 50 \"$LOG_BASE/logs/latest.log\"\n\
                 }} > {crash_txt}\n\
             else\n\
                 {{\n\
                     printf '=== Session Log Tail (exit %s) ===\\n' \"$EXIT_CODE\"\n\
                     tail -n 50 {session_log} 2>/dev/null || true\n\
                 }} > {crash_txt}\n\
             fi\n\
             exit \"$EXIT_CODE\"\n\
         else\n\
             rm -f {err_log} {crash_txt}\n\
         fi\n",
        session_log = SESSION_LOG,
        note = note,
        env_exports = env_exports,
        work_dir = shell_quote(&work_dir.to_string_lossy()),
        game_dir = shell_quote(&game_dir_str),
        san_id = shell_quote(&san_id),
        use_host_mangohud = use_host_mangohud,
        use_gamemode = use_gamemode,
        auto_backup_flag = auto_backup_flag,
        argv_array = argv_array_literal,
        crash_txt = LAST_CRASH_TXT,
        err_log = LAST_ERROR_LOG,
    );

    fs::write(HANDOFF_SCRIPT, script)
        .map_err(|e| format!("Failed to write {HANDOFF_SCRIPT}: {e}"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(HANDOFF_SCRIPT, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("Failed to chmod 0755 {HANDOFF_SCRIPT}: {e}"))?;
    }

    std::process::exit(42);
}

fn run_power_cmd(action: &str) -> Result<(), String> {
    if let Ok(status) = Command::new("sudo")
        .args(["-n", "/usr/bin/systemctl", action])
        .status()
    {
        if status.success() {
            return Ok(());
        }
    }

    let status = Command::new("systemctl")
        .arg(action)
        .status()
        .map_err(|e| format!("Failed to {action}: {e}"))?;

    if status.success() {
        Ok(())
    } else {
        Err(format!("systemctl {action} exited with {status}"))
    }
}

pub fn system_reboot() -> Result<(), String> {
    run_power_cmd("reboot")
}

pub fn system_shutdown() -> Result<(), String> {
    run_power_cmd("poweroff")
}
