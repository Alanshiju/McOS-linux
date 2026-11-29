use crate::backends::{BackendKind, GameCard};
use crate::config::{covers_dir, sanitize_id};
use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

const COVER_W: usize = 160;
const COVER_H: usize = 90;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoverTheme {
    Prism,
    MultiMc,
    Official,
    Modrinth,
    ATLauncher,
    Custom,
    Forge,
    Fabric,
    NeoForge,
    Quilt,
    Vanilla,
    Onboarding,
}

impl CoverTheme {
    pub fn from_card(card: &GameCard) -> Self {
        match card.backend_kind {
            BackendKind::PrismApp => Self::Prism,
            BackendKind::MultiMcApp => Self::MultiMc,
            BackendKind::Official => Self::Official,
            BackendKind::Modrinth => Self::Modrinth,
            BackendKind::ATLauncher => Self::ATLauncher,
            BackendKind::CustomLauncher | BackendKind::LocalApp => Self::Custom,
            BackendKind::PrismInstance
            | BackendKind::MultiMcInstance
            | BackendKind::CustomInstance => match card.loader_label.as_str() {
                "Forge" => Self::Forge,
                "NeoForge" => Self::NeoForge,
                "Fabric" => Self::Fabric,
                "Quilt" => Self::Quilt,
                "Vanilla" => Self::Vanilla,
                _ => match card.backend_kind {
                    BackendKind::MultiMcInstance => Self::MultiMc,
                    BackendKind::CustomInstance => Self::Custom,
                    _ => Self::Prism,
                },
            },
        }
    }

    pub fn accent(self) -> Color32 {
        match self {
            Self::Prism => Color32::from_rgb(0x2B, 0x6C, 0xB0),      // Sapphire Blue
            Self::MultiMc => Color32::from_rgb(0x43, 0x5B, 0x96),    // Steel Indigo
            Self::Official => Color32::from_rgb(0x2F, 0x85, 0x5A),   // Emerald Forest
            Self::Modrinth => Color32::from_rgb(0x24, 0x8A, 0x58),   // Modrinth Emerald
            Self::ATLauncher => Color32::from_rgb(0x2C, 0x8C, 0x82), // Slate Teal
            Self::Custom => Color32::from_rgb(0x3B, 0x6E, 0x8C),     // Cool Slate Blue
            Self::Forge => Color32::from_rgb(0xB8, 0x6B, 0x2E),      // Warm Copper
            Self::Fabric => Color32::from_rgb(0x2C, 0x8C, 0x82),     // Calm Teal
            Self::NeoForge => Color32::from_rgb(0xC0, 0x7A, 0x30),   // Muted Amber
            Self::Quilt => Color32::from_rgb(0x6D, 0x4C, 0x9E),      // Soft Plum
            Self::Vanilla => Color32::from_rgb(0x2F, 0x85, 0x5A),    // Deep Emerald
            Self::Onboarding => Color32::from_rgb(0x4A, 0x55, 0x68), // Neutral Steel
        }
    }
}

pub enum CoverArt<'a> {
    File(String),
    Texture(&'a TextureHandle),
}

pub struct CoverCache {
    textures: HashMap<CoverTheme, TextureHandle>,
    card_icons: HashMap<String, TextureHandle>,
    covers_dir: PathBuf,
}

impl CoverCache {
    pub fn new(ctx: &egui::Context) -> Self {
        let all_themes = [
            (CoverTheme::Prism, "cover_prism"),
            (CoverTheme::MultiMc, "cover_multimc"),
            (CoverTheme::Official, "cover_official"),
            (CoverTheme::Modrinth, "cover_modrinth"),
            (CoverTheme::ATLauncher, "cover_atlauncher"),
            (CoverTheme::Custom, "cover_custom"),
            (CoverTheme::Forge, "cover_forge"),
            (CoverTheme::Fabric, "cover_fabric"),
            (CoverTheme::NeoForge, "cover_neoforge"),
            (CoverTheme::Quilt, "cover_quilt"),
            (CoverTheme::Vanilla, "cover_vanilla"),
            (CoverTheme::Onboarding, "cover_onboarding"),
        ];

        let mut textures = HashMap::with_capacity(all_themes.len());
        for (theme, name) in all_themes {
            let handle =
                ctx.load_texture(name, generate_voxel_cover(theme), TextureOptions::NEAREST);
            textures.insert(theme, handle);
        }

        Self {
            textures,
            card_icons: HashMap::new(),
            covers_dir: covers_dir(),
        }
    }

    pub fn get(&self, card_id: &str, theme: CoverTheme) -> CoverArt<'_> {
        let san = sanitize_id(card_id);
        for ext in ["png", "jpg", "jpeg"] {
            let candidate = self.covers_dir.join(format!("{san}.{ext}"));
            if candidate.is_file() {
                return CoverArt::File(format!("file://{}", candidate.display()));
            }
        }
        let tex = self
            .textures
            .get(&theme)
            .or_else(|| self.textures.get(&CoverTheme::Vanilla))
            .expect("cover texture table initialized");
        CoverArt::Texture(tex)
    }

    pub fn get_card_icon(&self, card_id: &str) -> Option<&TextureHandle> {
        self.card_icons.get(card_id)
    }

    pub fn reload_card_icons(&mut self, ctx: &egui::Context, cards: &[GameCard]) {
        self.card_icons.clear();
        for card in cards {
            let Some(icon_path) = &card.icon_path else {
                continue;
            };
            let Ok(bytes) = fs::read(icon_path) else {
                continue;
            };
            if let Some(color_img) = decode_image_to_color_image(&bytes) {
                let handle = ctx.load_texture(
                    format!("card_icon_{}", sanitize_id(&card.id)),
                    color_img,
                    TextureOptions::NEAREST,
                );
                self.card_icons.insert(card.id.clone(), handle);
            }
        }
    }
}

fn decode_image_to_color_image(bytes: &[u8]) -> Option<ColorImage> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
}

fn hash2(x: usize, y: usize) -> f32 {
    let mut n = (x as u32).wrapping_mul(374_761_393) ^ (y as u32).wrapping_mul(668_265_263);
    n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    ((n ^ (n >> 16)) & 0xFFFF) as f32 / 65535.0_f32
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    let t = t.clamp(0.0_f32, 1.0_f32);
    (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8
}

fn generate_voxel_cover(theme: CoverTheme) -> ColorImage {
    let mut pixels = vec![Color32::BLACK; COVER_W * COVER_H];
    let hf = COVER_H as f32;

    for y in 0..COVER_H {
        let ny = y as f32 / hf;
        let by = y / 4;
        for x in 0..COVER_W {
            let bx = x / 4;
            let color = match theme {
                CoverTheme::Vanilla | CoverTheme::Official => voxel_vanilla(bx, by, ny),
                CoverTheme::Forge | CoverTheme::NeoForge => {
                    voxel_nether_forge(bx, by, ny, theme == CoverTheme::NeoForge)
                }
                CoverTheme::Fabric | CoverTheme::ATLauncher => voxel_fabric(bx, by, ny),
                CoverTheme::Quilt => voxel_quilt(bx, by, ny),
                CoverTheme::Prism | CoverTheme::MultiMc => {
                    voxel_portal(bx, by, ny, theme == CoverTheme::Prism)
                }
                CoverTheme::Modrinth => voxel_modrinth(bx, by, ny),
                CoverTheme::Custom | CoverTheme::Onboarding => voxel_slate(bx, by, ny),
            };
            pixels[y * COVER_W + x] = color;
        }
    }

    ColorImage {
        size: [COVER_W, COVER_H],
        pixels,
    }
}

fn voxel_vanilla(bx: usize, by: usize, ny: f32) -> Color32 {
    let mut c = Color32::from_rgb(
        lerp_u8(16, 30, ny),
        lerp_u8(24, 52, ny),
        lerp_u8(42, 78, ny),
    );
    if (bx >= 31 && bx <= 34) && (by >= 3 && by <= 6) {
        return Color32::from_rgb(203, 213, 225);
    }
    if (by == 5 || by == 6) && ((bx >= 6 && bx <= 11) || (bx >= 20 && bx <= 24)) {
        return Color32::from_rgb(100, 116, 139);
    }
    if ny < 0.48_f32 && hash2(bx, by) > 0.96_f32 {
        c = Color32::from_rgb(148, 163, 184);
    }

    let ground_by = 14 + ((bx as f32 * 0.35_f32).sin() * 1.6_f32) as usize;
    if (bx == 10 || bx == 11) && by >= 10 && by < ground_by {
        return Color32::from_rgb(78, 54, 34);
    }
    if (bx >= 8 && bx <= 13) && (by >= 6 && by <= 9) {
        return if hash2(bx, by) > 0.4_f32 {
            Color32::from_rgb(38, 108, 66)
        } else {
            Color32::from_rgb(28, 84, 52)
        };
    }

    if by == ground_by {
        if hash2(bx, by) > 0.35_f32 {
            Color32::from_rgb(47, 133, 90)
        } else {
            Color32::from_rgb(39, 108, 72)
        }
    } else if by > ground_by {
        if hash2(bx, by) > 0.4_f32 {
            Color32::from_rgb(86, 58, 36)
        } else {
            Color32::from_rgb(68, 46, 30)
        }
    } else {
        c
    }
}

fn voxel_nether_forge(bx: usize, by: usize, ny: f32, warm_amber: bool) -> Color32 {
    let top_r = if warm_amber { 34 } else { 26 };
    let bot_r = if warm_amber { 76 } else { 58 };
    let mut c = Color32::from_rgb(
        lerp_u8(top_r, bot_r, ny),
        lerp_u8(16, 26, ny),
        lerp_u8(20, 22, ny),
    );
    if by >= 14 {
        let n = hash2(bx, by);
        if by >= 19 {
            return if n > 0.5_f32 {
                Color32::from_rgb(184, 88, 36)
            } else {
                Color32::from_rgb(154, 64, 28)
            };
        }
        return if n > 0.55_f32 {
            Color32::from_rgb(44, 39, 46)
        } else {
            Color32::from_rgb(32, 29, 35)
        };
    }
    if (bx >= 17 && bx <= 22 && by == 11)
        || (bx >= 18 && bx <= 21 && by == 12)
        || (bx >= 17 && bx <= 22 && by == 13)
    {
        return Color32::from_rgb(71, 85, 105);
    }
    if hash2(bx, by) > 0.95_f32 {
        c = Color32::from_rgb(192, 122, 48);
    }
    c
}

fn voxel_fabric(bx: usize, by: usize, ny: f32) -> Color32 {
    let base = Color32::from_rgb(
        lerp_u8(18, 22, ny),
        lerp_u8(34, 60, ny),
        lerp_u8(54, 68, ny),
    );
    if (bx + by) % 4 == 0 {
        Color32::from_rgb(44, 140, 130)
    } else if (bx + 22 - by) % 4 == 0 {
        Color32::from_rgb(56, 86, 128)
    } else {
        base
    }
}

fn voxel_quilt(bx: usize, by: usize, ny: f32) -> Color32 {
    let base = Color32::from_rgb(
        lerp_u8(26, 44, ny),
        lerp_u8(20, 28, ny),
        lerp_u8(46, 68, ny),
    );
    if (bx + by) % 4 == 0 {
        Color32::from_rgb(109, 76, 158)
    } else if (bx + 22 - by) % 4 == 0 {
        Color32::from_rgb(74, 56, 114)
    } else {
        base
    }
}

fn voxel_portal(bx: usize, by: usize, ny: f32, prism_cyan: bool) -> Color32 {
    let in_frame_x = bx >= 14 && bx <= 25;
    let in_frame_y = by >= 4 && by <= 18;
    let on_border = (bx == 14 || bx == 25 || by == 4 || by == 18) && in_frame_x && in_frame_y;
    if on_border {
        return if hash2(bx, by) > 0.4_f32 {
            Color32::from_rgb(24, 28, 42)
        } else {
            Color32::from_rgb(34, 42, 62)
        };
    }
    if in_frame_x && in_frame_y {
        return match (prism_cyan, hash2(bx, by) > 0.45_f32) {
            (true, true) => Color32::from_rgb(43, 108, 176),
            (true, false) => Color32::from_rgb(30, 82, 138),
            (false, true) => Color32::from_rgb(67, 91, 150),
            (false, false) => Color32::from_rgb(50, 68, 118),
        };
    }
    Color32::from_rgb(
        lerp_u8(14, 20, ny),
        lerp_u8(18, 28, ny),
        lerp_u8(28, 44, ny),
    )
}

fn voxel_modrinth(bx: usize, by: usize, ny: f32) -> Color32 {
    let base = Color32::from_rgb(
        lerp_u8(14, 22, ny),
        lerp_u8(32, 58, ny),
        lerp_u8(24, 40, ny),
    );
    if (bx >= 16 && bx <= 23) && (by >= 6 && by <= 15) && ((bx + by) % 2 == 0) {
        return Color32::from_rgb(36, 138, 88);
    }
    base
}

fn voxel_slate(bx: usize, by: usize, ny: f32) -> Color32 {
    let mtn_by = 14 + ((bx as f32 * 0.25_f32).cos() * 2.2_f32) as usize;
    if by >= mtn_by {
        if hash2(bx, by) > 0.4_f32 {
            Color32::from_rgb(24, 30, 42)
        } else {
            Color32::from_rgb(32, 40, 56)
        }
    } else {
        Color32::from_rgb(
            lerp_u8(18, 36, ny),
            lerp_u8(26, 48, ny),
            lerp_u8(40, 72, ny),
        )
    }
}
