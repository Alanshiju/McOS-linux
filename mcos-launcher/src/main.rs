mod artwork;
mod backends;
mod commands;
mod config;
mod launch;
mod scanner;
mod sysinfo;

use artwork::{CoverArt, CoverCache, CoverTheme};
use backends::{probe_standard_backends, BackendKind, DetectedBackend, GameCard};
use commands::{
    execute_quick_action_streaming, execute_shell_streaming, read_gpu_fan_curve_active, ConsoleMsg,
    QuickAction, QuickStatus,
};
use config::{sync_mangohud_config, CardProfile, CustomLauncherConfig, LauncherConfig};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Id, Key, LayerId, Layout, Mesh, Order,
    Pos2, Rect, RichText, Shape, Stroke, Vec2,
};
use scanner::scan_all_cards;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};
use sysinfo::SystemStats;

const MAX_LOG_LINES: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Games,
    Terminal,
    Settings,
}

#[derive(Debug, Clone)]
enum ConsoleTile {
    Card(GameCard),
    Onboarding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PowerConfirm {
    Reboot,
    Shutdown,
}

#[derive(Debug, Clone)]
struct ToastNotification {
    text: String,
    accent: Color32,
    created: Instant,
    duration: f32,
}

struct CustomLauncherDraft {
    name: String,
    command: String,
    args: String,
    instances_dir: String,
    game_dir_hint: String,
}

impl Default for CustomLauncherDraft {
    fn default() -> Self {
        Self {
            name: String::new(),
            command: String::new(),
            args: String::new(),
            instances_dir: String::new(),
            game_dir_hint: String::new(),
        }
    }
}

struct McOsLauncher {
    cfg: LauncherConfig,
    cards: Vec<GameCard>,
    backends: Vec<DetectedBackend>,
    covers: CoverCache,
    stats: SystemStats,
    quick_status: QuickStatus,
    last_poll: Instant,
    active_tab: ActiveTab,
    focused_tile: usize,
    scroll_to_focused: bool,
    hero_wash_color: Color32,
    tab_underline_x: f32,
    tab_underline_w: f32,
    tab_underline_init: bool,
    toast: Option<ToastNotification>,
    error_banner: Option<String>,
    power_confirm: Option<PowerConfirm>,
    dragging_safe_zone: bool,
    settings_saved_at: Option<Instant>,
    // Settings draft inputs
    draft_prism_dir: String,
    draft_multimc_dir: String,
    custom_draft: CustomLauncherDraft,
    // Persistent Terminal & Quick Commands state
    cmd_log: Vec<String>,
    cmd_rx: Option<Receiver<ConsoleMsg>>,
    cmd_running: bool,
    cmd_input: String,
    cmd_history: Vec<String>,
    history_cursor: Option<usize>,
    refocus_terminal: bool,
    gpu_fan_curve: bool,
}

impl McOsLauncher {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        configure_theme(&cc.egui_ctx);

        let mut cfg = LauncherConfig::load_or_create();
        cfg.bottom_safe_margin_pct = cfg.bottom_safe_margin_pct.clamp(0.0_f32, 0.40_f32);

        let cards = scan_all_cards(&cfg);
        let backends = probe_standard_backends(&cfg);
        let mut covers = CoverCache::new(&cc.egui_ctx);
        covers.reload_card_icons(&cc.egui_ctx, &cards);

        let mut stats = SystemStats::default();
        stats.poll();
        let quick_status = QuickStatus::poll();
        let gpu_fan_curve = read_gpu_fan_curve_active();
        let mut error_banner = launch::read_and_clear_last_error();
        let mut active_tab = ActiveTab::Games;
        let mut toast = None;
        let mut cmd_log = vec![
            "McOS-linux Terminal & Quick Commands ready. Output persists until cleared."
                .to_string(),
        ];

        if let Some(crash_text) = launch::read_and_archive_last_crash() {
            cmd_log.push("=== Last session exited with error — crash trace loaded ===".to_string());
            for line in crash_text.lines() {
                cmd_log.push(line.to_string());
            }
            if cmd_log.len() > MAX_LOG_LINES {
                let drain_count = cmd_log.len() - MAX_LOG_LINES;
                cmd_log.drain(0..drain_count);
            }
            let banner_msg = "Last session exited with error — crash trace loaded".to_string();
            error_banner = Some(banner_msg.clone());
            toast = Some(ToastNotification {
                text: banner_msg,
                accent: Color32::from_rgb(0xE8, 0x5D, 0x5D),
                created: Instant::now(),
                duration: 6.0_f32,
            });
            active_tab = ActiveTab::Terminal;
        }

        let draft_prism_dir = cfg
            .prism_dir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let draft_multimc_dir = cfg
            .multimc_dir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();

        Self {
            cfg,
            cards,
            backends,
            covers,
            stats,
            quick_status,
            last_poll: Instant::now(),
            active_tab,
            focused_tile: 0,
            scroll_to_focused: false,
            hero_wash_color: CoverTheme::Prism.accent(),
            tab_underline_x: 0.0_f32,
            tab_underline_w: 60.0_f32,
            tab_underline_init: false,
            toast,
            error_banner,
            power_confirm: None,
            dragging_safe_zone: false,
            settings_saved_at: None,
            draft_prism_dir,
            draft_multimc_dir,
            custom_draft: CustomLauncherDraft::default(),
            cmd_log,
            cmd_rx: None,
            cmd_running: false,
            cmd_input: String::new(),
            cmd_history: Vec::new(),
            history_cursor: None,
            refocus_terminal: false,
            gpu_fan_curve,
        }
    }

    fn show_toast(&mut self, text: String, accent: Color32, duration: f32) {
        self.toast = Some(ToastNotification {
            text,
            accent,
            created: Instant::now(),
            duration,
        });
    }

    fn save_config(&mut self) {
        match self.cfg.save() {
            Ok(()) => {
                self.settings_saved_at = Some(Instant::now());
            }
            Err(e) => {
                self.show_toast(e.clone(), Color32::from_rgb(0xB8, 0x3B, 0x3B), 4.5_f32);
                self.error_banner = Some(e);
            }
        }
    }

    fn push_log_line(&mut self, line: String) {
        for part in line.lines() {
            self.cmd_log.push(part.to_string());
        }
        if line.is_empty() {
            self.cmd_log.push(String::new());
        }
        if self.cmd_log.len() > MAX_LOG_LINES {
            let excess = self.cmd_log.len() - MAX_LOG_LINES;
            self.cmd_log.drain(0..excess);
        }
    }

    fn refresh_cards(&mut self, ctx: &egui::Context) {
        self.cards = scan_all_cards(&self.cfg);
        self.backends = probe_standard_backends(&self.cfg);
        self.covers.reload_card_icons(ctx, &self.cards);

        let total = self.build_tiles().len();
        if total > 0 && self.focused_tile >= total {
            self.focused_tile = total - 1;
        }

        let count = self.cards.len();
        let plural = if count == 1 { "" } else { "s" };
        self.show_toast(
            format!("Rescanned: {count} card{plural} found"),
            CoverTheme::Official.accent(),
            3.0_f32,
        );
        ctx.request_repaint();
    }

    fn build_tiles(&self) -> Vec<ConsoleTile> {
        if self.cards.is_empty() {
            vec![ConsoleTile::Onboarding]
        } else {
            self.cards.iter().cloned().map(ConsoleTile::Card).collect()
        }
    }

    fn tile_meta(&self, tile: &ConsoleTile) -> TileMeta {
        match tile {
            ConsoleTile::Onboarding => TileMeta {
                title: "No Launchers Detected".to_string(),
                card_id: "onboarding".to_string(),
                has_icon: false,
                theme: CoverTheme::Onboarding,
                badge: "GET STARTED".to_string(),
                cta_label: "INSTALL PRISM",
                pills: vec![
                    "Supports Prism / MultiMC / Official / Modrinth / ATLauncher".to_string(),
                    "Drop *.AppImage or *.sh in ~/launchers/".to_string(),
                    "Add [[launchers]] in Settings".to_string(),
                ],
            },
            ConsoleTile::Card(card) => {
                let theme = CoverTheme::from_card(card);
                let profile = CardProfile::load(&card.id);
                let eff_hud = profile.mangohud.unwrap_or(self.cfg.enable_overlay);
                let eff_gl_off = profile.disable_glthread.unwrap_or(self.cfg.disable_glthread);
                let eff_gm = profile.gamemode.unwrap_or(self.cfg.enable_gamemode);
                let eff_bak = profile.auto_backup.unwrap_or(self.cfg.auto_backup);

                let mut pills = vec![
                    card.subtitle.clone(),
                    BackendKind::category_name(card.backend_kind).to_string(),
                ];
                if let Some(ver) = &card.mc_version {
                    pills.push(format!("MC {ver}"));
                }
                pills.extend([
                    if eff_hud {
                        "MangoHud ON".to_string()
                    } else {
                        "MangoHud OFF".to_string()
                    },
                    if eff_gl_off {
                        "glthread OFF".to_string()
                    } else {
                        "glthread Auto".to_string()
                    },
                ]);
                if eff_gm {
                    pills.push("GameMode ON".to_string());
                }
                if card
                    .launch_spec
                    .as_ref()
                    .is_some_and(|s| s.game_dir_hint.is_some())
                {
                    pills.push(if eff_bak {
                        "Auto-Backup ON".to_string()
                    } else {
                        "Auto-Backup OFF".to_string()
                    });
                }

                TileMeta {
                    title: card.title.clone(),
                    card_id: card.id.clone(),
                    has_icon: self.covers.get_card_icon(&card.id).is_some(),
                    theme,
                    badge: card.badge.clone(),
                    cta_label: card.cta_label,
                    pills,
                }
            }
        }
    }

    fn run_quick_action(&mut self, ctx: &egui::Context, action: QuickAction, cmd_display: &str) {
        if self.cmd_running {
            return;
        }
        self.push_log_line(format!("$ {cmd_display}"));
        let (tx, rx) = mpsc::channel();
        self.cmd_rx = Some(rx);
        self.cmd_running = true;
        let cfg_clone = self.cfg.clone();
        let ctx_clone = ctx.clone();
        std::thread::spawn(move || {
            execute_quick_action_streaming(action, &cfg_clone, &tx, &ctx_clone);
        });
    }

    fn run_shell_command(&mut self, ctx: &egui::Context) {
        let cmd = self.cmd_input.trim().to_string();
        if cmd.is_empty() || self.cmd_running {
            return;
        }
        if self.cmd_history.last().map(String::as_str) != Some(cmd.as_str()) {
            self.cmd_history.push(cmd.clone());
        }
        self.history_cursor = None;
        self.cmd_input.clear();
        self.refocus_terminal = true;
        self.push_log_line(format!("$ {cmd}"));

        let (tx, rx) = mpsc::channel();
        self.cmd_rx = Some(rx);
        self.cmd_running = true;
        let ctx_clone = ctx.clone();
        std::thread::spawn(move || {
            execute_shell_streaming(&cmd, &tx, &ctx_clone);
        });
    }

    fn handle_keyboard(&mut self, ctx: &egui::Context, tile_count: usize) {
        if self.power_confirm.is_some() {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.power_confirm = None;
            } else if ctx.input(|i| i.key_pressed(Key::Enter)) {
                self.execute_power_confirm();
            }
            return;
        }

        if ctx.input(|i| i.key_pressed(Key::F1)) {
            self.active_tab = ActiveTab::Games;
        } else if ctx.input(|i| i.key_pressed(Key::F2)) {
            self.active_tab = ActiveTab::Terminal;
            self.quick_status = QuickStatus::poll();
            self.gpu_fan_curve = read_gpu_fan_curve_active();
        } else if ctx.input(|i| i.key_pressed(Key::F3)) {
            self.active_tab = ActiveTab::Settings;
            self.backends = probe_standard_backends(&self.cfg);
        }

        if self.active_tab != ActiveTab::Games || tile_count == 0 {
            return;
        }

        if ctx.input(|i| i.key_pressed(Key::R) || i.key_pressed(Key::F5)) {
            self.refresh_cards(ctx);
            self.stats.poll();
        }

        let right = ctx.input(|i| {
            i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::D) || i.key_pressed(Key::Tab)
        });
        let left = ctx.input(|i| i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::A));
        let activate = ctx.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Space));

        if right {
            self.focused_tile = (self.focused_tile + 1) % tile_count;
            self.scroll_to_focused = true;
        } else if left {
            self.focused_tile = (self.focused_tile + tile_count - 1) % tile_count;
            self.scroll_to_focused = true;
        }

        if activate {
            let tiles = self.build_tiles();
            if let Some(tile) = tiles.get(self.focused_tile).cloned() {
                self.trigger_tile(ctx, &tile);
            }
        }
    }

    fn trigger_tile(&mut self, ctx: &egui::Context, tile: &ConsoleTile) {
        self.error_banner = None;
        match tile {
            ConsoleTile::Onboarding => {
                self.active_tab = ActiveTab::Terminal;
                self.quick_status = QuickStatus::poll();
                self.run_quick_action(
                    ctx,
                    QuickAction::InstallPrism,
                    "install or check Prism Launcher",
                );
            }
            ConsoleTile::Card(card) => {
                if let Err(err) = launch::launch_card(&self.cfg, card) {
                    self.show_toast(err.clone(), Color32::from_rgb(0xB8, 0x3B, 0x3B), 4.0_f32);
                    self.error_banner = Some(err);
                }
            }
        }
    }

    fn execute_power_confirm(&mut self) {
        let Some(action) = self.power_confirm.take() else {
            return;
        };
        let res = match action {
            PowerConfirm::Reboot => launch::system_reboot(),
            PowerConfirm::Shutdown => launch::system_shutdown(),
        };
        if let Err(err) = res {
            self.error_banner = Some(err);
        }
    }
}

struct TileMeta {
    title: String,
    card_id: String,
    has_icon: bool,
    theme: CoverTheme,
    badge: String,
    cta_label: &'static str,
    pills: Vec<String>,
}

impl eframe::App for McOsLauncher {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Drain streaming console messages without clearing history
        let mut finished_code: Option<i32> = None;
        let mut disconnected = false;
        let mut incoming: Vec<String> = Vec::new();

        if let Some(rx) = &self.cmd_rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    ConsoleMsg::Line(l) => incoming.push(l),
                    ConsoleMsg::Finished(code) => {
                        finished_code = Some(code);
                        break;
                    }
                }
            }
            if finished_code.is_none() {
                if let Err(TryRecvError::Disconnected) = rx.try_recv() {
                    disconnected = true;
                }
            }
        }

        for line in incoming {
            if line.contains("GPU Fan: CURVE") {
                self.gpu_fan_curve = true;
                ctx.request_repaint();
            } else if line.contains("GPU Fan: AUTO") || line.contains("GPU Fan: N/A") {
                self.gpu_fan_curve = false;
                ctx.request_repaint();
            }
            self.push_log_line(line);
        }
        if let Some(code) = finished_code {
            self.push_log_line(format!("[exit {code}]"));
            self.cmd_running = false;
            self.cmd_rx = None;
            self.quick_status = QuickStatus::poll();
            self.gpu_fan_curve = read_gpu_fan_curve_active();
            self.stats.poll();
            self.refresh_cards(ctx);
            ctx.request_repaint();
        } else if disconnected {
            self.cmd_running = false;
            self.cmd_rx = None;
            self.quick_status = QuickStatus::poll();
            self.gpu_fan_curve = read_gpu_fan_curve_active();
            self.stats.poll();
        }

        if self.last_poll.elapsed() >= Duration::from_secs(2) {
            self.stats.poll();
            if self.active_tab == ActiveTab::Terminal && !self.cmd_running {
                self.quick_status = QuickStatus::poll();
                self.gpu_fan_curve = read_gpu_fan_curve_active();
            }
            self.last_poll = Instant::now();
        }

        if self.cmd_running || self.toast.is_some() {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            ctx.request_repaint_after(Duration::from_millis(250));
        }

        let tiles = self.build_tiles();
        self.handle_keyboard(ctx, tiles.len());

        // Smooth 0.35s RGB lerp for ambient hero wash matching focused tile
        let active_theme = tiles
            .get(self.focused_tile)
            .map(|t| self.tile_meta(t).theme)
            .unwrap_or(CoverTheme::Prism);
        let target_wash = active_theme.accent();
        let dt = ctx.input(|i| i.unstable_dt).clamp(0.001_f32, 0.05_f32);
        let wash_alpha = (dt / 0.35_f32).clamp(0.0_f32, 1.0_f32);
        let next_wash = lerp_color(self.hero_wash_color, target_wash, wash_alpha);
        if next_wash != self.hero_wash_color {
            self.hero_wash_color = next_wash;
            ctx.request_repaint();
        }

        let screen_rect = ctx.screen_rect();
        let safe_pct = 1.0_f32 - self.cfg.bottom_safe_margin_pct.clamp(0.0_f32, 0.40_f32);
        let usable_height = (screen_rect.height() * safe_pct).max(260.0_f32);
        let safe_rect = Rect::from_min_size(
            screen_rect.min,
            Vec2::new(screen_rect.width(), usable_height),
        );

        draw_console_backdrop(ctx, screen_rect, usable_height, self.hero_wash_color);

        egui::Area::new(Id::new("mcos_safe_zone_root"))
            .fixed_pos(safe_rect.min)
            .order(Order::Middle)
            .show(ctx, |ui| {
                ui.set_clip_rect(safe_rect);
                ui.set_min_size(safe_rect.size());
                ui.set_max_size(safe_rect.size());

                ui.vertical(|ui| {
                    self.render_top_bar(ctx, ui, safe_rect.width());

                    if let Some(err) = self.error_banner.clone() {
                        ui.add_space(6.0_f32);
                        self.render_error_banner(ui, &err, safe_rect.width());
                    }

                    let content_h =
                        (safe_rect.max.y - ui.cursor().top() - 8.0_f32).max(160.0_f32);
                    ui.allocate_ui_with_layout(
                        Vec2::new(safe_rect.width(), content_h),
                        Layout::top_down(Align::LEFT),
                        |ui| match self.active_tab {
                            ActiveTab::Games => self.render_games_tab(ctx, ui, &tiles),
                            ActiveTab::Terminal => self.render_terminal_tab(ctx, ui),
                            ActiveTab::Settings => self.render_settings_tab(ctx, ui),
                        },
                    );
                });
            });

        if self.dragging_safe_zone {
            let overlay = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("safe_line")));
            let y = screen_rect.min.y + usable_height;
            overlay.line_segment(
                [Pos2::new(0.0_f32, y), Pos2::new(screen_rect.max.x, y)],
                Stroke::new(2.0_f32, Color32::from_rgb(0xF0, 0xF6, 0xFC)),
            );
        }

        self.render_toast(ctx, screen_rect.width());

        if let Some(action) = self.power_confirm {
            let label = match action {
                PowerConfirm::Reboot => "Reboot System?",
                PowerConfirm::Shutdown => "Shut Down System?",
            };
            egui::Window::new(label)
                .collapsible(false)
                .resizable(false)
                .anchor(
                    Align2::CENTER_TOP,
                    Vec2::new(0.0_f32, usable_height * 0.25_f32),
                )
                .frame(console_surface_frame(14))
                .show(ctx, |ui| {
                    ui.add_space(6.0_f32);
                    ui.label(
                        RichText::new("Confirm power action (Enter to confirm, Esc to cancel).")
                            .color(Color32::from_rgb(0xF2, 0xF6, 0xFA)),
                    );
                    ui.add_space(12.0_f32);
                    ui.horizontal(|ui| {
                        if console_cta_button(
                            ui,
                            "Confirm",
                            Color32::from_rgb(0xB8, 0x3B, 0x3B),
                            true,
                        )
                        .clicked()
                        {
                            self.execute_power_confirm();
                        }
                        ui.add_space(8.0_f32);
                        if console_cta_button(
                            ui,
                            "Cancel",
                            Color32::from_rgb(38, 46, 58),
                            false,
                        )
                        .clicked()
                        {
                            self.power_confirm = None;
                        }
                    });
                });
        }
    }
}

impl McOsLauncher {
    fn render_top_bar(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, total_w: f32) {
        let bar_rect = Rect::from_min_size(ui.cursor().min, Vec2::new(total_w, 48.0_f32));
        ui.allocate_space(Vec2::new(total_w, 48.0_f32));

        let painter = ui.painter();
        painter.rect_filled(
            bar_rect,
            CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(14, 18, 26, 220),
        );
        painter.line_segment(
            [
                Pos2::new(bar_rect.min.x, bar_rect.max.y),
                Pos2::new(bar_rect.max.x, bar_rect.max.y),
            ],
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 22)),
        );

        let inner = bar_rect.shrink2(Vec2::new(22.0_f32, 6.0_f32));
        let mut bar_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::left_to_right(Align::Center)),
        );

        bar_ui.label(
            RichText::new("McOS-linux")
                .font(FontId::proportional(15.5_f32))
                .strong()
                .color(Color32::from_rgb(0xF2, 0xF6, 0xFA)),
        );
        bar_ui.add_space(22.0_f32);

        let mut active_tab_rect = Rect::NOTHING;
        let tabs = [
            (ActiveTab::Games, "Games"),
            (ActiveTab::Terminal, "Terminal"),
            (ActiveTab::Settings, "Settings"),
        ];
        for (tab, label) in tabs {
            let is_active = self.active_tab == tab;
            let text_color = if is_active {
                Color32::from_rgb(0xF2, 0xF6, 0xFA)
            } else {
                Color32::from_rgb(0x8E, 0x9A, 0xAB)
            };
            let resp = bar_ui.add(
                egui::Button::new(
                    RichText::new(label)
                        .font(FontId::proportional(15.0_f32))
                        .strong()
                        .color(text_color),
                )
                .frame(false)
                .min_size(Vec2::new(66.0_f32, 30.0_f32)),
            );
            if resp.clicked() {
                self.active_tab = tab;
                if tab == ActiveTab::Terminal {
                    self.quick_status = QuickStatus::poll();
                    self.gpu_fan_curve = read_gpu_fan_curve_active();
                } else if tab == ActiveTab::Settings {
                    self.backends = probe_standard_backends(&self.cfg);
                }
            }
            if is_active {
                active_tab_rect = resp.rect;
            }
            bar_ui.add_space(10.0_f32);
        }

        if active_tab_rect != Rect::NOTHING {
            let target_x = active_tab_rect.min.x + 6.0_f32;
            let target_w = (active_tab_rect.width() - 12.0_f32).max(24.0_f32);
            if !self.tab_underline_init {
                self.tab_underline_x = target_x;
                self.tab_underline_w = target_w;
                self.tab_underline_init = true;
            } else {
                let dt = ctx.input(|i| i.unstable_dt).clamp(0.001_f32, 0.05_f32);
                let factor = (dt / 0.18_f32).clamp(0.0_f32, 1.0_f32);
                let dx = target_x - self.tab_underline_x;
                let dw = target_w - self.tab_underline_w;
                if dx.abs() > 0.3_f32 || dw.abs() > 0.3_f32 {
                    self.tab_underline_x += dx * factor;
                    self.tab_underline_w += dw * factor;
                    ctx.request_repaint();
                } else {
                    self.tab_underline_x = target_x;
                    self.tab_underline_w = target_w;
                }
            }
            let uy = bar_rect.max.y - 2.5_f32;
            bar_ui.painter().line_segment(
                [
                    Pos2::new(self.tab_underline_x, uy),
                    Pos2::new(self.tab_underline_x + self.tab_underline_w, uy),
                ],
                Stroke::new(2.5_f32, Color32::from_rgb(0xF0, 0xF6, 0xFC)),
            );
        }

        bar_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if circular_icon_button(ui, IconKind::Power, "Power Off").clicked() {
                self.power_confirm = Some(PowerConfirm::Shutdown);
            }
            ui.add_space(6.0_f32);
            if circular_icon_button(ui, IconKind::Reboot, "Reboot").clicked() {
                self.power_confirm = Some(PowerConfirm::Reboot);
            }
            ui.add_space(6.0_f32);
            if circular_icon_button(ui, IconKind::Rescan, "Rescan (F5)").clicked() {
                self.refresh_cards(ctx);
                self.stats.poll();
            }

            ui.add_space(12.0_f32);

            let net_up = self.stats.net_status != "OFFLINE";
            let dot_color = if net_up {
                Color32::from_rgb(0x2F, 0x85, 0x5A)
            } else {
                Color32::from_rgb(0xC0, 0x7A, 0x30)
            };
            let net_label = if self.stats.net_status.starts_with("ETH") {
                "ETH"
            } else if self.stats.net_status.starts_with("WIFI") {
                "WIFI"
            } else {
                "OFFLINE"
            };
            ui.horizontal(|ui| {
                let (dot_rect, _) =
                    ui.allocate_exact_size(Vec2::new(10.0_f32, 18.0_f32), egui::Sense::hover());
                ui.painter()
                    .circle_filled(dot_rect.center(), 4.0_f32, dot_color);
                ui.label(
                    RichText::new(net_label)
                        .font(FontId::proportional(12.5_f32))
                        .color(Color32::from_rgb(0x8E, 0x9A, 0xAB)),
                );
            });

            ui.add_space(10.0_f32);

            let cpu_text = match (self.stats.cpu_temp_c, self.stats.cpu_usage_pct) {
                (Some(t), _) => format!("CPU {t:.0}°C"),
                (None, Some(u)) => format!("CPU {u}%"),
                (None, None) => "CPU --".to_string(),
            };
            telemetry_pill(ui, &cpu_text, Color32::from_rgb(0xF2, 0xF6, 0xFA));

            ui.add_space(6.0_f32);

            let gpu_text = match self.stats.gpu_temp_c {
                Some(t) => format!("GPU {t:.0}°C"),
                None => "GPU --".to_string(),
            };
            telemetry_pill(ui, &gpu_text, Color32::from_rgb(0xF2, 0xF6, 0xFA));

            ui.add_space(6.0_f32);

            let free_gb = self.stats.ram_avail_mb as f32 / 1024.0_f32;
            let ram_text = format!("Free {free_gb:.1} GB");
            telemetry_pill(ui, &ram_text, Color32::from_rgb(0xF2, 0xF6, 0xFA));
        });
    }

    fn render_error_banner(&mut self, ui: &mut egui::Ui, msg: &str, total_w: f32) {
        let banner_w = (total_w - 44.0_f32).max(320.0_f32);
        ui.horizontal(|ui| {
            ui.add_space(22.0_f32);
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(92, 26, 30, 210))
                .corner_radius(CornerRadius::same(10))
                .stroke(Stroke::new(
                    1.0_f32,
                    Color32::from_rgba_unmultiplied(184, 59, 59, 180),
                ))
                .inner_margin(egui::Margin::symmetric(14, 7))
                .show(ui, |ui| {
                    ui.set_width(banner_w - 28.0_f32);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(msg)
                                .font(FontId::proportional(13.0_f32))
                                .color(Color32::from_rgb(0xF2, 0xF6, 0xFA)),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Dismiss").clicked() {
                                self.error_banner = None;
                            }
                        });
                    });
                });
        });
    }

    fn render_toast(&mut self, ctx: &egui::Context, screen_w: f32) {
        let Some(toast) = &self.toast else {
            return;
        };
        let elapsed = toast.created.elapsed().as_secs_f32();
        let total = toast.duration;
        if elapsed >= total {
            self.toast = None;
            return;
        }
        ctx.request_repaint();

        let enter_t = (elapsed / 0.22_f32).clamp(0.0_f32, 1.0_f32);
        let exit_t = ((total - elapsed) / 0.25_f32).clamp(0.0_f32, 1.0_f32);
        let vis = enter_t.min(exit_t);
        let ease = 1.0_f32 - (1.0_f32 - vis).powi(3);
        let y_pos = 62.0_f32 - (1.0_f32 - ease) * 14.0_f32;
        let alpha = (ease * 235.0_f32) as u8;

        egui::Area::new(Id::new("mcos_toast"))
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0_f32, y_pos))
            .order(Order::Foreground)
            .show(ctx, |ui| {
                ui.set_max_width((screen_w - 40.0_f32).max(200.0_f32));
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(20, 25, 34, alpha))
                    .corner_radius(CornerRadius::same(16))
                    .stroke(Stroke::new(
                        1.0_f32,
                        Color32::from_rgba_unmultiplied(
                            toast.accent.r(),
                            toast.accent.g(),
                            toast.accent.b(),
                            alpha,
                        ),
                    ))
                    .inner_margin(egui::Margin::symmetric(16, 8))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(&toast.text)
                                .font(FontId::proportional(13.5_f32))
                                .strong()
                                .color(Color32::from_rgba_unmultiplied(0xF2, 0xF6, 0xFA, alpha)),
                        );
                    });
            });
    }

    fn render_games_tab(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, tiles: &[ConsoleTile]) {
        let avail_h = ui.available_height();
        let avail_w = ui.available_width();
        let upper_h = (avail_h * 0.56_f32).max(190.0_f32);
        let lower_h = (avail_h - upper_h - 6.0_f32).max(105.0_f32);

        // Upper Band: Horizontal Console Carousel
        ui.allocate_ui_with_layout(
            Vec2::new(avail_w, upper_h),
            Layout::top_down(Align::LEFT),
            |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("mcos_media_bar")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(22.0_f32);
                        ui.horizontal(|ui| {
                            ui.add_space(28.0_f32);
                            let tile_size = Vec2::new(210.0_f32, 145.0_f32);
                            for (idx, tile) in tiles.iter().enumerate() {
                                let meta = self.tile_meta(tile);
                                let is_focused = self.focused_tile == idx;
                                let (hovered, clicked, base_rect) = self.draw_console_tile(
                                    ctx,
                                    ui,
                                    idx,
                                    tile_size,
                                    is_focused,
                                    &meta,
                                );
                                if hovered && self.focused_tile != idx {
                                    self.focused_tile = idx;
                                }
                                if self.scroll_to_focused && is_focused {
                                    ui.scroll_to_rect(
                                        base_rect.expand(24.0_f32),
                                        Some(Align::Center),
                                    );
                                    self.scroll_to_focused = false;
                                }
                                if clicked {
                                    self.focused_tile = idx;
                                    self.trigger_tile(ctx, tile);
                                }
                                ui.add_space(18.0_f32);
                            }
                            ui.add_space(16.0_f32);
                        });
                        ui.add_space(22.0_f32);
                    });
            },
        );

        // Lower Band: Focused Item Action Strip & Per-Card Profile Controls
        if let Some(active_tile) = tiles.get(self.focused_tile).cloned() {
            let meta = self.tile_meta(&active_tile);
            let pad_x = 28.0_f32;
            let strip_w = (avail_w - pad_x * 2.0_f32).max(320.0_f32);

            ui.horizontal(|ui| {
                ui.add_space(pad_x);
                console_surface_frame(16)
                    .inner_margin(egui::Margin::symmetric(20, 12))
                    .show(ui, |ui| {
                        ui.set_width(strip_w - 40.0_f32);
                        ui.set_min_height((lower_h - 28.0_f32).max(82.0_f32));

                        ui.horizontal_centered(|ui| {
                            let right_reserve = match active_tile {
                                ConsoleTile::Card(_) => 440.0_f32,
                                ConsoleTile::Onboarding => 290.0_f32,
                            };
                            ui.vertical(|ui| {
                                ui.set_max_width((strip_w - right_reserve).max(200.0_f32));
                                ui.label(
                                    RichText::new(&meta.title)
                                        .font(FontId::proportional(20.0_f32))
                                        .strong()
                                        .color(Color32::from_rgb(0xF2, 0xF6, 0xFA)),
                                );
                                ui.add_space(6.0_f32);
                                ui.horizontal_wrapped(|ui| {
                                    for pill in &meta.pills {
                                        telemetry_pill(
                                            ui,
                                            pill,
                                            Color32::from_rgb(0x8E, 0x9A, 0xAB),
                                        );
                                    }
                                    if !self.cards.is_empty() {
                                        telemetry_pill(
                                            ui,
                                            &format!("{} cards", self.cards.len()),
                                            Color32::from_rgb(0x5C, 0x67, 0x78),
                                        );
                                    }
                                });
                            });

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if console_cta_button(
                                    ui,
                                    meta.cta_label,
                                    meta.theme.accent(),
                                    true,
                                )
                                .clicked()
                                {
                                    self.trigger_tile(ctx, &active_tile);
                                }

                                match &active_tile {
                                    ConsoleTile::Onboarding => {
                                        ui.add_space(8.0_f32);
                                        if console_cta_button(
                                            ui,
                                            "CHECK LAUNCHERS",
                                            Color32::from_rgb(38, 46, 58),
                                            true,
                                        )
                                        .clicked()
                                        {
                                            self.active_tab = ActiveTab::Terminal;
                                            self.quick_status = QuickStatus::poll();
                                            self.run_quick_action(
                                                ctx,
                                                QuickAction::CheckLaunchers,
                                                "check launchers, Flatpak & APT availability",
                                            );
                                        }
                                    }
                                    ConsoleTile::Card(card) => {
                                        ui.add_space(12.0_f32);
                                        let mut profile = CardProfile::load(&card.id);
                                        let mut changed = false;

                                        ui.vertical(|ui| {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new("Card Profile:")
                                                        .font(FontId::proportional(11.5_f32))
                                                        .color(Color32::from_rgb(0x8E, 0x9A, 0xAB)),
                                                );
                                                if !profile.is_empty()
                                                    && compact_chip_button(
                                                        ui,
                                                        "Reset",
                                                        false,
                                                    )
                                                    .clicked()
                                                {
                                                    profile = CardProfile::default();
                                                    changed = true;
                                                }
                                            });
                                            ui.add_space(4.0_f32);
                                            ui.horizontal(|ui| {
                                                let hud_txt = match profile.mangohud {
                                                    None => "HUD: Global",
                                                    Some(true) => "HUD: ON",
                                                    Some(false) => "HUD: OFF",
                                                };
                                                if compact_chip_button(
                                                    ui,
                                                    hud_txt,
                                                    profile.mangohud.is_some(),
                                                )
                                                .clicked()
                                                {
                                                    profile.mangohud = cycle_opt_bool(profile.mangohud);
                                                    changed = true;
                                                }

                                                let gl_txt = match profile.disable_glthread {
                                                    None => "glthread: Global",
                                                    Some(true) => "glthread: OFF",
                                                    Some(false) => "glthread: Auto",
                                                };
                                                if compact_chip_button(
                                                    ui,
                                                    gl_txt,
                                                    profile.disable_glthread.is_some(),
                                                )
                                                .clicked()
                                                {
                                                    profile.disable_glthread =
                                                        cycle_opt_bool(profile.disable_glthread);
                                                    changed = true;
                                                }
                                            });
                                            ui.add_space(4.0_f32);
                                            ui.horizontal(|ui| {
                                                let gm_txt = match profile.gamemode {
                                                    None => "GameMode: Global",
                                                    Some(true) => "GameMode: ON",
                                                    Some(false) => "GameMode: OFF",
                                                };
                                                if compact_chip_button(
                                                    ui,
                                                    gm_txt,
                                                    profile.gamemode.is_some(),
                                                )
                                                .clicked()
                                                {
                                                    profile.gamemode = cycle_opt_bool(profile.gamemode);
                                                    changed = true;
                                                }

                                                let bak_txt = match profile.auto_backup {
                                                    None => "Backup: Global",
                                                    Some(true) => "Backup: ON",
                                                    Some(false) => "Backup: OFF",
                                                };
                                                if compact_chip_button(
                                                    ui,
                                                    bak_txt,
                                                    profile.auto_backup.is_some(),
                                                )
                                                .clicked()
                                                {
                                                    profile.auto_backup =
                                                        cycle_opt_bool(profile.auto_backup);
                                                    changed = true;
                                                }
                                            });
                                        });

                                        if changed {
                                            match profile.save(&card.id) {
                                                Ok(()) => {
                                                    self.show_toast(
                                                        format!("Saved profile for {}", card.title),
                                                        Color32::from_rgb(0x4E, 0xC9, 0x7A),
                                                        2.0_f32,
                                                    );
                                                }
                                                Err(err) => {
                                                    self.show_toast(
                                                        format!("Profile save failed: {err}"),
                                                        Color32::from_rgb(0xE8, 0x5D, 0x5D),
                                                        4.0_f32,
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                            });
                        });
                    });
            });
        }
    }

    fn draw_console_tile(
        &self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        idx: usize,
        size: Vec2,
        focused: bool,
        meta: &TileMeta,
    ) -> (bool, bool, Rect) {
        let (base_rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
        let hovered = response.hovered();
        let active_target = if hovered || focused { 1.0_f32 } else { 0.0_f32 };
        let raw_t =
            ctx.animate_value_with_time(Id::new(("console_tile", idx)), active_target, 0.16_f32);
        if raw_t > 0.0_f32 && raw_t < 1.0_f32 {
            ctx.request_repaint();
        }
        let ease = 1.0_f32 - (1.0_f32 - raw_t).powi(3);

        if ui.is_rect_visible(base_rect) {
            let scale = 1.0_f32 + 0.08_f32 * ease;
            let lift_y = -8.0_f32 * ease;
            let rect = Rect::from_center_size(
                base_rect.center() + Vec2::new(0.0_f32, lift_y),
                base_rect.size() * scale,
            );
            let accent = meta.theme.accent();
            let painter = ui.painter();

            painter.rect_filled(
                rect.translate(Vec2::new(0.0_f32, 4.0_f32 + 6.0_f32 * ease)),
                CornerRadius::same(16),
                Color32::from_rgba_unmultiplied(0, 0, 0, (90.0_f32 + 65.0_f32 * ease) as u8),
            );

            if ease > 0.02_f32 {
                painter.rect_filled(
                    rect.expand(5.5_f32 * ease),
                    CornerRadius::same(19),
                    Color32::from_rgba_unmultiplied(
                        accent.r(),
                        accent.g(),
                        accent.b(),
                        (55.0_f32 * ease) as u8,
                    ),
                );
                painter.rect_filled(
                    rect.expand(3.0_f32 * ease),
                    CornerRadius::same(17),
                    Color32::from_rgba_unmultiplied(240, 246, 252, (40.0_f32 * ease) as u8),
                );
            }

            let zoom = 1.0_f32 + 0.06_f32 * ease;
            let uv_margin = (1.0_f32 - 1.0_f32 / zoom) * 0.5_f32;
            let uv = Rect::from_min_max(
                Pos2::new(uv_margin, uv_margin),
                Pos2::new(1.0_f32 - uv_margin, 1.0_f32 - uv_margin),
            );

            let cover_art = self.covers.get(&meta.card_id, meta.theme);
            let img = match cover_art {
                CoverArt::File(uri) => egui::Image::new(uri),
                CoverArt::Texture(tex) => egui::Image::new(tex),
            };
            img.uv(uv)
                .corner_radius(CornerRadius::same(14))
                .fit_to_exact_size(rect.size())
                .paint_at(ui, rect);

            let scrim_h = rect.height() * 0.44_f32;
            let scrim_rect = Rect::from_min_max(
                Pos2::new(rect.min.x, rect.max.y - scrim_h),
                rect.max,
            );
            painter.rect_filled(
                scrim_rect,
                CornerRadius {
                    nw: 0,
                    ne: 0,
                    sw: 14,
                    se: 14,
                },
                Color32::from_rgba_unmultiplied(10, 13, 18, 205),
            );

            if meta.has_icon {
                if let Some(icon_tex) = self.covers.get_card_icon(&meta.card_id) {
                    let icon_box = Rect::from_min_size(
                        Pos2::new(rect.min.x + 10.0_f32, rect.min.y + 10.0_f32),
                        Vec2::new(30.0_f32, 30.0_f32),
                    );
                    painter.rect_filled(
                        icon_box,
                        CornerRadius::same(7),
                        Color32::from_rgba_unmultiplied(14, 18, 26, 215),
                    );
                    painter.rect_stroke(
                        icon_box,
                        CornerRadius::same(7),
                        Stroke::new(
                            1.0_f32,
                            Color32::from_rgba_unmultiplied(255, 255, 255, 42),
                        ),
                        egui::StrokeKind::Inside,
                    );
                    let icon_inner = icon_box.shrink(3.0_f32);
                    egui::Image::new(icon_tex)
                        .fit_to_exact_size(icon_inner.size())
                        .paint_at(ui, icon_inner);
                }
            }

            let badge_galley = painter.layout_no_wrap(
                meta.badge.clone(),
                FontId::proportional(10.0_f32),
                Color32::from_rgb(0xF2, 0xF6, 0xFA),
            );
            let badge_w = badge_galley.size().x + 14.0_f32;
            let badge_rect = Rect::from_min_size(
                Pos2::new(rect.max.x - 10.0_f32 - badge_w, rect.min.y + 10.0_f32),
                Vec2::new(badge_w, 20.0_f32),
            );
            painter.rect_filled(
                badge_rect,
                CornerRadius::same(10),
                Color32::from_rgba_unmultiplied(14, 18, 26, 215),
            );
            painter.rect_stroke(
                badge_rect,
                CornerRadius::same(10),
                Stroke::new(
                    1.0_f32,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 36),
                ),
                egui::StrokeKind::Inside,
            );
            painter.galley(
                Pos2::new(badge_rect.min.x + 7.0_f32, badge_rect.min.y + 3.5_f32),
                badge_galley,
                Color32::from_rgb(0xF2, 0xF6, 0xFA),
            );

            let title_galley = painter.layout(
                meta.title.clone(),
                FontId::proportional(14.5_f32),
                Color32::from_rgb(0xF2, 0xF6, 0xFA),
                rect.width() - 20.0_f32,
            );
            painter.galley(
                Pos2::new(
                    rect.min.x + 10.0_f32,
                    rect.max.y - title_galley.size().y - 10.0_f32,
                ),
                title_galley,
                Color32::from_rgb(0xF2, 0xF6, 0xFA),
            );

            if ease > 0.1_f32 {
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(14),
                    Stroke::new(
                        1.0_f32 + 1.5_f32 * ease,
                        Color32::from_rgba_unmultiplied(
                            0xF0,
                            0xF6,
                            0xFC,
                            (60.0_f32 + 195.0_f32 * ease) as u8,
                        ),
                    ),
                    egui::StrokeKind::Inside,
                );
            } else {
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(14),
                    Stroke::new(
                        1.0_f32,
                        Color32::from_rgba_unmultiplied(255, 255, 255, 26),
                    ),
                    egui::StrokeKind::Inside,
                );
            }
        }

        (hovered, response.clicked(), base_rect)
    }

    fn render_terminal_tab(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let avail_w = ui.available_width();
        let avail_h = ui.available_height();
        let pad_x = 22.0_f32;
        let inner_w = (avail_w - pad_x * 2.0_f32).max(280.0_f32);
        let cols: usize = 3;
        let gap = 10.0_f32;
        let btn_w = ((inner_w - gap * (cols as f32 - 1.0_f32)) / cols as f32).max(160.0_f32);

        let ssh_badge = if self.quick_status.ssh_active {
            format!("ON {}", self.quick_status.ipv4_addr)
        } else {
            "OFF".to_string()
        };
        let fan_temp = self
            .quick_status
            .gpu_temp_c
            .map(|t| format!("{t:.0}°C"))
            .unwrap_or_else(|| "N/A".to_string());
        let fan_pct = self
            .quick_status
            .gpu_pwm
            .map(|p| format!("{}%", (u16::from(p) * 100) / 255))
            .unwrap_or_else(|| "N/A".to_string());
        let (gpu_fan_title, fan_badge) = if !self.quick_status.gpu_fan_supported {
            ("GPU Fan: N/A", "Auto".to_string())
        } else if self.gpu_fan_curve {
            ("GPU Fan: Curve", format!("{fan_temp} {fan_pct}"))
        } else {
            ("GPU Fan: Auto", format!("AUTO {fan_temp}"))
        };

        let actions: [(&str, String, bool, Option<(QuickAction, &str)>); 6] = [
            (
                "Reset Network & SSH",
                self.quick_status.ipv4_addr.clone(),
                self.stats.net_status != "OFFLINE",
                Some((
                    QuickAction::ResetNetSsh,
                    "sudo -n /usr/local/bin/mcos-net-reset",
                )),
            ),
            (
                "Toggle SSH",
                ssh_badge,
                self.quick_status.ssh_active,
                Some((
                    QuickAction::ToggleSsh(self.quick_status.ssh_active),
                    "toggle ssh service",
                )),
            ),
            (
                "Kill Stuck Game",
                "pkill -9".to_string(),
                true,
                Some((
                    QuickAction::KillStuckGame,
                    "pkill -9 -f 'net.minecraft|cpw.mods|fml.loading|org.lwjgl'",
                )),
            ),
            (
                "RAM & ZRAM",
                "free+zram".to_string(),
                true,
                Some((QuickAction::CheckRamZram, "free -h && zramctl")),
            ),
            (
                gpu_fan_title,
                fan_badge,
                self.gpu_fan_curve,
                Some((
                    QuickAction::GpuFanStatus,
                    "sudo -n /usr/local/bin/mcos-gpu-fan",
                )),
            ),
            (
                "Check Launchers",
                format!("{} cards", self.cards.len()),
                !self.cards.is_empty(),
                None,
            ),
        ];

        let grid_h = 82.0_f32;
        let prompt_h = 40.0_f32;
        let bottom_margin = 12.0_f32;

        ui.add_space(6.0_f32);
        ui.horizontal(|ui| {
            ui.add_space(pad_x);
            ui.allocate_ui_with_layout(
                Vec2::new(inner_w, grid_h),
                Layout::top_down(Align::LEFT),
                |ui| {
                    for chunk in actions.chunks(cols) {
                        ui.horizontal(|ui| {
                            for (i, (title, badge, active, maybe_act)) in chunk.iter().enumerate() {
                                if quick_pill_button(
                                    ui,
                                    btn_w,
                                    title,
                                    badge,
                                    *active,
                                    !self.cmd_running,
                                ) {
                                    if let Some((act, disp)) = *maybe_act {
                                        if matches!(act, QuickAction::GpuFanStatus)
                                            && self.quick_status.gpu_fan_supported
                                        {
                                            self.gpu_fan_curve = !self.gpu_fan_curve;
                                            ctx.request_repaint();
                                        }
                                        self.run_quick_action(ctx, act, disp);
                                    } else {
                                        self.refresh_cards(ctx);
                                        self.run_quick_action(
                                            ctx,
                                            QuickAction::CheckLaunchers,
                                            "check launchers, Flatpak & APT availability",
                                        );
                                    }
                                }
                                if i + 1 < chunk.len() {
                                    ui.add_space(gap);
                                }
                            }
                        });
                        ui.add_space(6.0_f32);
                    }
                },
            );
        });

        ui.add_space(4.0_f32);

        // Embedded `$` input prompt + Run + Clear + Install Prism
        ui.horizontal(|ui| {
            ui.add_space(pad_x);
            console_surface_frame(12)
                .inner_margin(egui::Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.set_width(inner_w - 24.0_f32);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("$")
                                .font(FontId::monospace(14.5_f32))
                                .strong()
                                .color(Color32::from_rgb(0x2F, 0x85, 0x5A)),
                        );

                        let input_w = (ui.available_width() - 285.0_f32).max(120.0_f32);
                        let te_resp = ui.add_sized(
                            Vec2::new(input_w, 26.0_f32),
                            egui::TextEdit::singleline(&mut self.cmd_input)
                                .font(FontId::monospace(13.5_f32))
                                .hint_text("Enter bash command (Up/Down for history)..."),
                        );

                        if self.refocus_terminal {
                            te_resp.request_focus();
                            self.refocus_terminal = false;
                        }

                        if te_resp.has_focus() && !self.cmd_history.is_empty() {
                            if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                                let next_idx = match self.history_cursor {
                                    None => self.cmd_history.len().saturating_sub(1),
                                    Some(c) => c.saturating_sub(1),
                                };
                                self.history_cursor = Some(next_idx);
                                if let Some(h) = self.cmd_history.get(next_idx) {
                                    self.cmd_input = h.clone();
                                }
                            } else if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                                if let Some(c) = self.history_cursor {
                                    if c + 1 < self.cmd_history.len() {
                                        let next_idx = c + 1;
                                        self.history_cursor = Some(next_idx);
                                        if let Some(h) = self.cmd_history.get(next_idx) {
                                            self.cmd_input = h.clone();
                                        }
                                    } else {
                                        self.history_cursor = None;
                                        self.cmd_input.clear();
                                    }
                                }
                            }
                        }

                        if te_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            self.run_shell_command(ctx);
                            te_resp.request_focus();
                        }

                        if console_cta_button(
                            ui,
                            "Run",
                            Color32::from_rgb(0x2B, 0x6C, 0xB0),
                            !self.cmd_running,
                        )
                        .clicked()
                        {
                            self.run_shell_command(ctx);
                        }

                        if console_cta_button(ui, "Clear", Color32::from_rgb(38, 46, 58), true)
                            .clicked()
                        {
                            self.cmd_log.clear();
                            self.refocus_terminal = true;
                        }

                        if console_cta_button(
                            ui,
                            "Install Prism",
                            Color32::from_rgb(0x2F, 0x85, 0x5A),
                            !self.cmd_running,
                        )
                        .clicked()
                        {
                            self.run_quick_action(
                                ctx,
                                QuickAction::InstallPrism,
                                "install Prism Launcher (Flatpak/help)",
                            );
                        }
                    });
                });
        });

        ui.add_space(6.0_f32);

        let console_h = (avail_h - grid_h - prompt_h - bottom_margin - 18.0_f32).max(76.0_f32);
        ui.horizontal(|ui| {
            ui.add_space(pad_x);
            console_surface_frame(14)
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(inner_w - 20.0_f32);
                    ui.set_height(console_h - 20.0_f32);

                    let log_text = self.cmd_log.join("\n");
                    egui::ScrollArea::vertical()
                        .id_salt("terminal_log_scroll")
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(log_text)
                                        .font(FontId::monospace(12.5_f32))
                                        .color(Color32::from_rgb(0xF2, 0xF6, 0xFA)),
                                )
                                .selectable(true),
                            );
                        });
                });
        });
    }

    fn render_settings_tab(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        if let Some(saved_at) = self.settings_saved_at {
            if saved_at.elapsed() >= Duration::from_secs(2) {
                self.settings_saved_at = None;
            }
        }

        self.dragging_safe_zone = false;

        egui::ScrollArea::vertical()
            .id_salt("settings_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let scroll_w = ui.available_width();
                let pad_x = 22.0_f32;
                let card_outer_w = (scroll_w - pad_x * 2.0_f32).clamp(260.0_f32, 740.0_f32);
                let left_pad = ((scroll_w - card_outer_w) * 0.5_f32).max(pad_x);
                let row_inner_w = (card_outer_w - 32.0_f32).max(220.0_f32);

                ui.add_space(8.0_f32);

                ui.horizontal(|ui| {
                    ui.add_space(left_pad);
                    ui.label(
                        RichText::new("Settings & Launchers")
                            .font(FontId::proportional(15.5_f32))
                            .strong()
                            .color(Color32::from_rgb(0xF2, 0xF6, 0xFA)),
                    );
                    if self.settings_saved_at.is_some() {
                        ui.add_space(10.0_f32);
                        telemetry_pill(ui, "Saved", Color32::from_rgb(0x2F, 0x85, 0x5A));
                    }
                });

                ui.add_space(8.0_f32);

                // 1. Bottom LCD Safe-Zone (%)
                let mut pct_display = (self.cfg.bottom_safe_margin_pct * 100.0_f32).round();
                let mut safe_changed = false;
                let mut safe_dragged = false;
                Self::settings_row_card(
                    ui,
                    left_pad,
                    row_inner_w,
                    "Bottom Screen Safe-Zone (%)",
                    "Keeps all UI above any obscured bottom screen region",
                    |ui| {
                        let sl_w = (row_inner_w * 0.34_f32).clamp(130.0_f32, 210.0_f32);
                        ui.spacing_mut().slider_width = (sl_w - 60.0_f32).max(60.0_f32);
                        let resp = ui.add(
                            egui::Slider::new(&mut pct_display, 0.0_f32..=40.0_f32)
                                .suffix("%")
                                .step_by(1.0),
                        );
                        safe_dragged = resp.dragged();
                        safe_changed = resp.changed();
                    },
                );
                if safe_dragged {
                    self.dragging_safe_zone = true;
                }
                if safe_changed {
                    self.cfg.bottom_safe_margin_pct =
                        (pct_display / 100.0_f32).clamp(0.0_f32, 0.40_f32);
                    self.save_config();
                }

                // 2. Hardware Overlay (MangoHud)
                let overlay_on = self.cfg.enable_overlay;
                let mut overlay_toggled = false;
                Self::settings_row_card(
                    ui,
                    left_pad,
                    row_inner_w,
                    "Hardware Overlay (MangoHud)",
                    "Top-left FPS & temp HUD (--dlsym)",
                    |ui| {
                        let (label, fill) = toggle_style(overlay_on);
                        if console_cta_button(ui, label, fill, true).clicked() {
                            overlay_toggled = true;
                        }
                    },
                );
                if overlay_toggled {
                    self.cfg.enable_overlay = !self.cfg.enable_overlay;
                    self.save_config();
                    if self.cfg.enable_overlay {
                        if let Err(e) = sync_mangohud_config() {
                            self.error_banner = Some(e);
                        }
                    }
                }

                // 3. Disable mesa_glthread (2-core OpenGL stability)
                let gl_off = self.cfg.disable_glthread;
                let mut gl_toggled = false;
                Self::settings_row_card(
                    ui,
                    left_pad,
                    row_inner_w,
                    "Dual-Core OpenGL Tuning (mesa_glthread=false)",
                    "Reduces worker-thread contention on 2-core CPUs",
                    |ui| {
                        let (label, fill) = toggle_style(gl_off);
                        if console_cta_button(ui, label, fill, true).clicked() {
                            gl_toggled = true;
                        }
                    },
                );
                if gl_toggled {
                    self.cfg.disable_glthread = !self.cfg.disable_glthread;
                    self.save_config();
                }

                // 4. GameMode Integration
                let gm_on = self.cfg.enable_gamemode;
                let mut gm_toggled = false;
                Self::settings_row_card(
                    ui,
                    left_pad,
                    row_inner_w,
                    "GameMode Integration",
                    "Wraps launches with gamemoderun when installed",
                    |ui| {
                        let (label, fill) = toggle_style(gm_on);
                        if console_cta_button(ui, label, fill, true).clicked() {
                            gm_toggled = true;
                        }
                    },
                );
                if gm_toggled {
                    self.cfg.enable_gamemode = !self.cfg.enable_gamemode;
                    self.save_config();
                }

                // 5. Rolling World Backups
                let bak_on = self.cfg.auto_backup;
                let mut bak_toggled = false;
                Self::settings_row_card(
                    ui,
                    left_pad,
                    row_inner_w,
                    "Post-Exit World Backups (zstd)",
                    "Keeps newest 3 compressed saves/ archives per instance",
                    |ui| {
                        let (label, fill) = toggle_style(bak_on);
                        if console_cta_button(ui, label, fill, true).clicked() {
                            bak_toggled = true;
                        }
                    },
                );
                if bak_toggled {
                    self.cfg.auto_backup = !self.cfg.auto_backup;
                    self.save_config();
                }

                // 6. Optional Prism / MultiMC Override Directories
                let mut apply_paths = false;
                let te_w = (row_inner_w * 0.42_f32).clamp(150.0_f32, 290.0_f32);
                Self::settings_block_card(
                    ui,
                    left_pad,
                    row_inner_w,
                    "Launcher Data Paths (Optional)",
                    "Leave blank to auto-detect standard & Flatpak locations",
                    |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Prism Dir:")
                                    .font(FontId::proportional(12.5_f32))
                                    .color(Color32::from_rgb(0xD8, 0xE2, 0xEF)),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add_sized(
                                    Vec2::new(te_w, 24.0_f32),
                                    egui::TextEdit::singleline(&mut self.draft_prism_dir)
                                        .hint_text("~/.local/share/PrismLauncher (auto)"),
                                );
                            });
                        });
                        ui.add_space(4.0_f32);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("MultiMC Dir:")
                                    .font(FontId::proportional(12.5_f32))
                                    .color(Color32::from_rgb(0xD8, 0xE2, 0xEF)),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add_sized(
                                    Vec2::new(te_w, 24.0_f32),
                                    egui::TextEdit::singleline(&mut self.draft_multimc_dir)
                                        .hint_text("~/.local/share/multimc (auto)"),
                                );
                            });
                        });
                        ui.add_space(6.0_f32);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if console_cta_button(
                                ui,
                                "Apply & Rescan",
                                Color32::from_rgb(0x2B, 0x6C, 0xB0),
                                true,
                            )
                            .clicked()
                            {
                                apply_paths = true;
                            }
                        });
                    },
                );
                if apply_paths {
                    self.cfg.prism_dir = opt_path(&self.draft_prism_dir);
                    self.cfg.multimc_dir = opt_path(&self.draft_multimc_dir);
                    self.save_config();
                    self.refresh_cards(ctx);
                }

                // 7. Detected Launchers Status
                let backends_snapshot = self.backends.clone();
                Self::settings_block_card(
                    ui,
                    left_pad,
                    row_inner_w,
                    "Detected Launchers",
                    "Auto-scanned binaries, Flatpaks, and ~/launchers/*.AppImage",
                    |ui| {
                        for b in &backends_snapshot {
                            ui.horizontal(|ui| {
                                let pill_col = if b.available {
                                    Color32::from_rgb(0x4E, 0xC9, 0x7A)
                                } else {
                                    Color32::from_rgb(0x8E, 0x9A, 0xAB)
                                };
                                telemetry_pill(
                                    ui,
                                    if b.available { "READY" } else { "MISSING" },
                                    pill_col,
                                );
                                ui.label(
                                    RichText::new(b.name)
                                        .font(FontId::proportional(12.5_f32))
                                        .strong()
                                        .color(Color32::from_rgb(0xF2, 0xF6, 0xFA)),
                                );
                                ui.label(
                                    RichText::new(&b.detail)
                                        .font(FontId::proportional(11.5_f32))
                                        .color(Color32::from_rgb(0x8E, 0x9A, 0xAB)),
                                );
                            });
                            ui.add_space(3.0_f32);
                        }
                    },
                );

                // 8. Custom `[[launchers]]` List + Add Form
                let mut remove_idx: Option<usize> = None;
                let mut add_custom = false;
                let existing_customs = self.cfg.launchers.clone();
                Self::settings_block_card(
                    ui,
                    left_pad,
                    row_inner_w,
                    "Custom Launchers ([[launchers]])",
                    "Register any AppImage, Flatpak, or wrapper in ~/.config/mcos/config.toml",
                    |ui| {
                        for (idx, c) in existing_customs.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("{}  ->  {}", c.name, c.command))
                                        .font(FontId::proportional(12.5_f32))
                                        .color(Color32::from_rgb(0xD8, 0xE2, 0xEF)),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if compact_chip_button(ui, "Remove", false).clicked() {
                                        remove_idx = Some(idx);
                                    }
                                });
                            });
                            ui.add_space(3.0_f32);
                        }

                        if !existing_customs.is_empty() {
                            ui.add_space(6.0_f32);
                        }

                        let field_w = (row_inner_w * 0.54_f32).clamp(160.0_f32, 380.0_f32);
                        form_field_row(ui, "Name", field_w, &mut self.custom_draft.name, "e.g. Custom Pack");
                        form_field_row(
                            ui,
                            "Command",
                            field_w,
                            &mut self.custom_draft.command,
                            "~/launchers/app.AppImage or flatpak run ...",
                        );
                        form_field_row(
                            ui,
                            "Args",
                            field_w,
                            &mut self.custom_draft.args,
                            "Optional space-separated args, e.g. --launch {instance}",
                        );
                        form_field_row(
                            ui,
                            "Instances Dir",
                            field_w,
                            &mut self.custom_draft.instances_dir,
                            "Optional path for per-instance cards",
                        );
                        form_field_row(
                            ui,
                            "Game Dir Hint",
                            field_w,
                            &mut self.custom_draft.game_dir_hint,
                            "Optional saves/ & crash-reports/ base path",
                        );

                        ui.add_space(6.0_f32);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if console_cta_button(
                                ui,
                                "Add Custom Launcher",
                                Color32::from_rgb(0x2F, 0x85, 0x5A),
                                true,
                            )
                            .clicked()
                            {
                                add_custom = true;
                            }
                        });
                    },
                );

                if let Some(idx) = remove_idx {
                    if idx < self.cfg.launchers.len() {
                        self.cfg.launchers.remove(idx);
                        self.save_config();
                        self.refresh_cards(ctx);
                    }
                }
                if add_custom {
                    let name = self.custom_draft.name.trim().to_string();
                    let command = self.custom_draft.command.trim().to_string();
                    if name.is_empty() || command.is_empty() {
                        self.show_toast(
                            "Name and Command are required to add a custom launcher.".to_string(),
                            Color32::from_rgb(0xC0, 0x7A, 0x30),
                            3.5_f32,
                        );
                    } else {
                        let args = self
                            .custom_draft
                            .args
                            .split_whitespace()
                            .map(String::from)
                            .collect();
                        self.cfg.launchers.push(CustomLauncherConfig {
                            name,
                            command,
                            args,
                            instances_dir: opt_path(&self.custom_draft.instances_dir),
                            game_dir_hint: opt_path(&self.custom_draft.game_dir_hint),
                            env: HashMap::new(),
                        });
                        self.custom_draft = CustomLauncherDraft::default();
                        self.save_config();
                        self.refresh_cards(ctx);
                    }
                }

                ui.add_space(12.0_f32);
            });
    }

    fn settings_row_card<F: FnOnce(&mut egui::Ui)>(
        ui: &mut egui::Ui,
        left_pad: f32,
        row_inner_w: f32,
        title: &str,
        hint: &str,
        control: F,
    ) {
        ui.horizontal(|ui| {
            ui.add_space(left_pad);
            console_surface_frame(12)
                .inner_margin(egui::Margin::symmetric(14, 8))
                .show(ui, |ui| {
                    ui.set_width(row_inner_w);
                    ui.horizontal_centered(|ui| {
                        ui.vertical(|ui| {
                            ui.set_max_width((row_inner_w * 0.56_f32).max(120.0_f32));
                            ui.label(
                                RichText::new(title)
                                    .font(FontId::proportional(13.5_f32))
                                    .strong()
                                    .color(Color32::from_rgb(0xF2, 0xF6, 0xFA)),
                            );
                            ui.label(
                                RichText::new(hint)
                                    .font(FontId::proportional(11.5_f32))
                                    .color(Color32::from_rgb(0x8E, 0x9A, 0xAB)),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), control);
                    });
                });
        });
        ui.add_space(6.0_f32);
    }

    fn settings_block_card<F: FnOnce(&mut egui::Ui)>(
        ui: &mut egui::Ui,
        left_pad: f32,
        row_inner_w: f32,
        title: &str,
        hint: &str,
        body: F,
    ) {
        ui.horizontal(|ui| {
            ui.add_space(left_pad);
            console_surface_frame(12)
                .inner_margin(egui::Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_width(row_inner_w);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(title)
                                .font(FontId::proportional(13.5_f32))
                                .strong()
                                .color(Color32::from_rgb(0xF2, 0xF6, 0xFA)),
                        );
                        ui.label(
                            RichText::new(hint)
                                .font(FontId::proportional(11.5_f32))
                                .color(Color32::from_rgb(0x8E, 0x9A, 0xAB)),
                        );
                        ui.add_space(6.0_f32);
                        body(ui);
                    });
                });
        });
        ui.add_space(6.0_f32);
    }
}

fn opt_path(s: &str) -> Option<PathBuf> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

fn cycle_opt_bool(val: Option<bool>) -> Option<bool> {
    match val {
        None => Some(true),
        Some(true) => Some(false),
        Some(false) => None,
    }
}

fn toggle_style(on: bool) -> (&'static str, Color32) {
    if on {
        ("ON", Color32::from_rgb(0x2F, 0x85, 0x5A))
    } else {
        ("OFF", Color32::from_rgb(38, 46, 58))
    }
}

fn form_field_row(
    ui: &mut egui::Ui,
    label: &str,
    field_w: f32,
    buf: &mut String,
    hint: &str,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(label)
                .font(FontId::proportional(12.0_f32))
                .color(Color32::from_rgb(0xD8, 0xE2, 0xEF)),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_sized(
                Vec2::new(field_w, 22.0_f32),
                egui::TextEdit::singleline(buf).hint_text(hint),
            );
        });
    });
    ui.add_space(3.0_f32);
}

fn compact_chip_button(ui: &mut egui::Ui, text: &str, highlighted: bool) -> egui::Response {
    let fill = if highlighted {
        Color32::from_rgb(0x2B, 0x6C, 0xB0)
    } else {
        Color32::from_rgb(32, 40, 52)
    };
    ui.add(
        egui::Button::new(
            RichText::new(text)
                .font(FontId::proportional(11.5_f32))
                .color(Color32::from_rgb(0xF2, 0xF6, 0xFA)),
        )
        .fill(fill)
        .stroke(Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(255, 255, 255, 24),
        ))
        .corner_radius(CornerRadius::same(8)),
    )
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0_f32, 1.0_f32);
    let mix = |x: u8, y: u8| -> u8 {
        (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8
    };
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

fn draw_console_backdrop(
    ctx: &egui::Context,
    rect: Rect,
    usable_height: f32,
    wash_accent: Color32,
) {
    let painter = ctx.layer_painter(LayerId::new(Order::Background, Id::new("console_bg")));

    let top_col = Color32::from_rgb(0x13, 0x1A, 0x24);
    let bot_col = Color32::from_rgb(0x09, 0x0C, 0x10);

    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top_col);
    mesh.colored_vertex(rect.right_top(), top_col);
    mesh.colored_vertex(rect.right_bottom(), bot_col);
    mesh.colored_vertex(rect.left_bottom(), bot_col);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(mesh));

    let wash_center = Pos2::new(rect.width() * 0.36_f32, usable_height * 0.28_f32);
    let wash_radius = rect.width() * 0.42_f32;
    for step in (1..=6).rev() {
        let frac = step as f32 / 6.0_f32;
        let alpha = ((1.0_f32 - frac * 0.78_f32) * 34.0_f32) as u8;
        painter.circle_filled(
            wash_center,
            wash_radius * frac,
            Color32::from_rgba_unmultiplied(
                wash_accent.r(),
                wash_accent.g(),
                wash_accent.b(),
                alpha,
            ),
        );
    }

    if usable_height < rect.height() {
        let dead_rect = Rect::from_min_max(
            Pos2::new(rect.min.x, rect.min.y + usable_height),
            rect.max,
        );
        painter.rect_filled(dead_rect, CornerRadius::ZERO, bot_col);
    }
}

fn console_surface_frame(radius: u8) -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(20, 25, 34, 228))
        .corner_radius(CornerRadius::same(radius))
        .stroke(Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(255, 255, 255, 22),
        ))
}

fn telemetry_pill(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(20, 25, 34, 210))
        .corner_radius(CornerRadius::same(11))
        .inner_margin(egui::Margin::symmetric(9, 3))
        .stroke(Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(255, 255, 255, 22),
        ))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .font(FontId::proportional(12.0_f32))
                    .color(color),
            );
        });
}

fn console_cta_button(
    ui: &mut egui::Ui,
    label: &str,
    fill: Color32,
    enabled: bool,
) -> egui::Response {
    let actual_fill = if enabled {
        fill
    } else {
        Color32::from_rgb(28, 34, 44)
    };
    let btn = egui::Button::new(
        RichText::new(label)
            .font(FontId::proportional(13.5_f32))
            .strong()
            .color(Color32::from_rgb(0xF2, 0xF6, 0xFA)),
    )
    .fill(actual_fill)
    .stroke(Stroke::new(
        1.0_f32,
        Color32::from_rgba_unmultiplied(255, 255, 255, 34),
    ))
    .corner_radius(CornerRadius::same(14))
    .min_size(Vec2::new(68.0_f32, 30.0_f32));
    ui.add_enabled(enabled, btn)
}

#[derive(Clone, Copy)]
enum IconKind {
    Rescan,
    Reboot,
    Power,
}

fn circular_icon_button(ui: &mut egui::Ui, kind: IconKind, tooltip: &str) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(30.0_f32, 30.0_f32), egui::Sense::click());
    let hovered = response.hovered();
    let fill = if hovered {
        match kind {
            IconKind::Power => Color32::from_rgba_unmultiplied(184, 59, 59, 200),
            _ => Color32::from_rgba_unmultiplied(45, 55, 72, 220),
        }
    } else {
        Color32::from_rgba_unmultiplied(20, 25, 34, 210)
    };
    let painter = ui.painter();
    let c = rect.center();
    painter.circle_filled(c, 14.0_f32, fill);
    painter.circle_stroke(
        c,
        14.0_f32,
        Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(255, 255, 255, if hovered { 64 } else { 24 }),
        ),
    );

    let fg = Color32::from_rgb(0xF2, 0xF6, 0xFA);
    match kind {
        IconKind::Rescan => {
            let r = 6.0_f32;
            let pts: Vec<Pos2> = (0..=10)
                .map(|i| {
                    let a = -0.4_f32 + (i as f32 / 10.0_f32) * 4.8_f32;
                    Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r)
                })
                .collect();
            painter.add(Shape::line(pts, Stroke::new(1.6_f32, fg)));
            painter.circle_filled(
                Pos2::new(c.x + r * 0.9_f32, c.y - r * 0.35_f32),
                1.8_f32,
                fg,
            );
        }
        IconKind::Reboot => {
            let r = 6.0_f32;
            let top_arc: Vec<Pos2> = (0..=6)
                .map(|i| {
                    let a = std::f32::consts::PI + 0.35_f32 + (i as f32 / 6.0_f32) * 2.4_f32;
                    Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r)
                })
                .collect();
            let bot_arc: Vec<Pos2> = (0..=6)
                .map(|i| {
                    let a = 0.35_f32 + (i as f32 / 6.0_f32) * 2.4_f32;
                    Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r)
                })
                .collect();
            painter.add(Shape::line(top_arc, Stroke::new(1.6_f32, fg)));
            painter.add(Shape::line(bot_arc, Stroke::new(1.6_f32, fg)));
            painter.circle_filled(
                Pos2::new(c.x + r * 0.85_f32, c.y - r * 0.4_f32),
                1.6_f32,
                fg,
            );
            painter.circle_filled(
                Pos2::new(c.x - r * 0.85_f32, c.y + r * 0.4_f32),
                1.6_f32,
                fg,
            );
        }
        IconKind::Power => {
            let r = 5.5_f32;
            let pts: Vec<Pos2> = (0..=10)
                .map(|i| {
                    let a = -0.9_f32 + (i as f32 / 10.0_f32) * 4.5_f32 - 0.65_f32;
                    Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r)
                })
                .collect();
            painter.add(Shape::line(pts, Stroke::new(1.6_f32, fg)));
            painter.line_segment(
                [Pos2::new(c.x, c.y - 6.5_f32), Pos2::new(c.x, c.y - 0.5_f32)],
                Stroke::new(1.8_f32, fg),
            );
        }
    }

    response.on_hover_text(tooltip)
}

fn quick_pill_button(
    ui: &mut egui::Ui,
    width: f32,
    title: &str,
    badge: &str,
    active: bool,
    enabled: bool,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(width, 36.0_f32),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );

    if ui.is_rect_visible(rect) {
        let fill = if response.hovered() && enabled {
            Color32::from_rgba_unmultiplied(34, 42, 56, 235)
        } else {
            Color32::from_rgba_unmultiplied(20, 25, 34, 228)
        };
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(10), fill);
        painter.rect_stroke(
            rect,
            CornerRadius::same(10),
            Stroke::new(
                1.0_f32,
                Color32::from_rgba_unmultiplied(255, 255, 255, 24),
            ),
            egui::StrokeKind::Inside,
        );

        let inner = rect.shrink2(Vec2::new(10.0_f32, 4.0_f32));
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::left_to_right(Align::Center)),
        );
        child.label(
            RichText::new(title)
                .font(FontId::proportional(12.5_f32))
                .strong()
                .color(Color32::from_rgb(0xF2, 0xF6, 0xFA)),
        );
        child.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let badge_color = if active {
                Color32::from_rgb(0x2F, 0x85, 0x5A)
            } else {
                Color32::from_rgb(0x8E, 0x9A, 0xAB)
            };
            ui.label(
                RichText::new(badge)
                    .font(FontId::proportional(11.5_f32))
                    .color(badge_color),
            );
        });
    }

    enabled && response.clicked()
}

fn configure_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = Color32::from_rgba_unmultiplied(20, 25, 34, 240);
    visuals.panel_fill = Color32::TRANSPARENT;
    ctx.set_visuals(visuals);
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("McOS-linux")
            .with_fullscreen(true)
            .with_decorations(false),
        ..Default::default()
    };

    eframe::run_native(
        "McOS-linux",
        options,
        Box::new(|cc| Ok(Box::new(McOsLauncher::new(cc)))),
    )
}
