use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory, IDWriteFactory5,
    IDWriteFontCollection,
};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::core::{Interface, PCWSTR};

use crate::config::{
    AppConfig, BarConfig, BarStyle, WorkspaceStyle, format_hex_color, parse_hex_color,
    try_parse_hex_color,
};
use crate::error::{AppError, Result};

/// Complete visual & layout UI Template that styles the Top Bar, Quick Launcher, and Settings GUI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiTemplate {
    pub name: String,
    pub source_format: String,
    pub style: BarStyle,
    pub ws_style: WorkspaceStyle,
    pub height: i32,
    pub opacity: u8,
    pub corner_radius: f32,
    pub border_width: f32,
    pub margin_x: i32,
    pub margin_top: i32,
    pub bg_color: String,
    pub surface_color: String,
    pub fg_color: String,
    pub accent_color: String,
    pub active_ws_color: String,
    pub border_color: String,
    pub font_family: Option<String>,
    pub font_size: Option<f32>,
    pub inner_gap: Option<i32>,
    pub outer_gap: Option<i32>,
}

impl Default for UiTemplate {
    fn default() -> Self {
        let bar = BarConfig::default();
        Self::from_bar_config(&bar, "Slate Cyan")
    }
}

impl UiTemplate {
    pub fn from_bar_config(bar: &BarConfig, name: &str) -> Self {
        Self {
            name: name.to_string(),
            source_format: "LumeDesk Template".into(),
            style: bar.style,
            ws_style: bar.ws_style,
            height: bar.height,
            opacity: bar.opacity,
            corner_radius: bar.corner_radius,
            border_width: bar.border_width,
            margin_x: bar.margin_x,
            margin_top: bar.margin_top,
            bg_color: bar.bg_color.clone(),
            surface_color: bar.surface_color.clone(),
            fg_color: bar.fg_color.clone(),
            accent_color: bar.accent_color.clone(),
            active_ws_color: bar.active_ws_color.clone(),
            border_color: bar.border_color.clone(),
            font_family: Some(bar.font_family.clone()),
            font_size: Some(bar.font_size),
            inner_gap: None,
            outer_gap: None,
        }
    }

    /// Applies this UI template onto `AppConfig` (updating Top Bar, Launcher, GUI palette, and optional gaps).
    pub fn apply_to_config(&self, cfg: &mut AppConfig) {
        cfg.bar.template_name = self.name.clone();
        cfg.bar.style = self.style;
        cfg.bar.ws_style = self.ws_style;
        cfg.bar.height = self.height;
        cfg.bar.opacity = self.opacity;
        cfg.bar.corner_radius = self.corner_radius;
        cfg.bar.border_width = self.border_width;
        cfg.bar.margin_x = self.margin_x;
        cfg.bar.margin_top = self.margin_top;
        cfg.bar.bg_color = normalize_hex(&self.bg_color, "#0F172A");
        cfg.bar.surface_color = normalize_hex(&self.surface_color, "#1E293B");
        cfg.bar.fg_color = normalize_hex(&self.fg_color, "#F1F5F9");
        cfg.bar.accent_color = normalize_hex(&self.accent_color, "#38BDF8");
        cfg.bar.active_ws_color = normalize_hex(&self.active_ws_color, "#0EA5E9");
        cfg.bar.border_color = normalize_hex(&self.border_color, &cfg.bar.accent_color);

        if let Some(ref fam) = self.font_family
            && !fam.trim().is_empty()
        {
            cfg.bar.font_family = fam.trim().to_string();
        }
        if let Some(sz) = self.font_size {
            cfg.bar.font_size = sz;
        }
        if let Some(ig) = self.inner_gap {
            cfg.tiling.inner_gap = ig;
        }
        if let Some(og) = self.outer_gap {
            cfg.tiling.outer_gap = og;
        }
        cfg.sanitize();
    }
}

/// Curated built-in starter UI templates showcasing Docked, Floating Pill, and 3-Island layouts.
pub fn builtin_templates() -> Vec<UiTemplate> {
    vec![
        UiTemplate {
            name: "Hyprland Mocha Islands".into(),
            source_format: "Built-in Preset".into(),
            style: BarStyle::SegmentedIslands,
            ws_style: WorkspaceStyle::Dots,
            height: 32,
            opacity: 242,
            corner_radius: 12.0,
            border_width: 1.2,
            margin_x: 14,
            margin_top: 6,
            bg_color: "#1E1E2E".into(),
            surface_color: "#313244".into(),
            fg_color: "#CDD6F4".into(),
            accent_color: "#CBA6F7".into(),
            active_ws_color: "#89B4FA".into(),
            border_color: "#CBA6F7".into(),
            font_family: None,
            font_size: Some(13.0),
            inner_gap: Some(10),
            outer_gap: Some(12),
        },
        UiTemplate {
            name: "Tokyo Night Floating Pill".into(),
            source_format: "Built-in Preset".into(),
            style: BarStyle::FloatingPill,
            ws_style: WorkspaceStyle::Roman,
            height: 32,
            opacity: 240,
            corner_radius: 10.0,
            border_width: 1.0,
            margin_x: 16,
            margin_top: 6,
            bg_color: "#1A1B26".into(),
            surface_color: "#24283B".into(),
            fg_color: "#C0CAF5".into(),
            accent_color: "#7AA2F7".into(),
            active_ws_color: "#3D59A1".into(),
            border_color: "#7AA2F7".into(),
            font_family: None,
            font_size: Some(13.0),
            inner_gap: Some(8),
            outer_gap: Some(12),
        },
        UiTemplate {
            name: "Cyber Kanji Islands".into(),
            source_format: "Built-in Preset".into(),
            style: BarStyle::SegmentedIslands,
            ws_style: WorkspaceStyle::Kanji,
            height: 34,
            opacity: 240,
            corner_radius: 8.0,
            border_width: 1.5,
            margin_x: 12,
            margin_top: 6,
            bg_color: "#090D16".into(),
            surface_color: "#131C2E".into(),
            fg_color: "#E2E8F0".into(),
            accent_color: "#22D3EE".into(),
            active_ws_color: "#0284C7".into(),
            border_color: "#22D3EE".into(),
            font_family: None,
            font_size: Some(13.0),
            inner_gap: Some(8),
            outer_gap: Some(10),
        },
        UiTemplate {
            name: "Gruvbox Material Dock".into(),
            source_format: "Built-in Preset".into(),
            style: BarStyle::DockedFull,
            ws_style: WorkspaceStyle::Numbers,
            height: 30,
            opacity: 248,
            corner_radius: 6.0,
            border_width: 1.0,
            margin_x: 0,
            margin_top: 0,
            bg_color: "#1D2021".into(),
            surface_color: "#282828".into(),
            fg_color: "#EBDBB2".into(),
            accent_color: "#FABD2F".into(),
            active_ws_color: "#D65D0E".into(),
            border_color: "#FABD2F".into(),
            font_family: None,
            font_size: Some(13.0),
            inner_gap: Some(8),
            outer_gap: Some(8),
        },
        UiTemplate {
            name: "Rose Pine Pill".into(),
            source_format: "Built-in Preset".into(),
            style: BarStyle::FloatingPill,
            ws_style: WorkspaceStyle::Dots,
            height: 32,
            opacity: 238,
            corner_radius: 14.0,
            border_width: 1.0,
            margin_x: 18,
            margin_top: 6,
            bg_color: "#191724".into(),
            surface_color: "#26233A".into(),
            fg_color: "#E0DEF4".into(),
            accent_color: "#EBBCBA".into(),
            active_ws_color: "#C4A7E7".into(),
            border_color: "#EBBCBA".into(),
            font_family: None,
            font_size: Some(13.0),
            inner_gap: Some(10),
            outer_gap: Some(12),
        },
    ]
}

/// Reads UTF-16 text directly from the Windows clipboard (`CF_UNICODETEXT`) for 1-click
/// template importing from Google websites (e.g. Windows Terminal Themes, Coolors, GitHub).
pub fn read_clipboard_text() -> Option<String> {
    const CF_UNICODETEXT: u32 = 13;

    // SAFETY: Standard Win32 clipboard read with guaranteed `CloseClipboard` and `GlobalUnlock`.
    unsafe {
        OpenClipboard(None).ok()?;
        let result = (|| -> Option<String> {
            let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
            let hglobal = HGLOBAL(handle.0);
            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while len < 512 * 1024 && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hglobal);
            Some(text)
        })();
        let _ = CloseClipboard();
        result
    }
}

/// Imports a UI Template from a local file (`.json`, `.toml`, `.css`, `.yaml`, `.yml`, `.txt`).
pub fn import_template_file(path: &Path) -> Result<UiTemplate> {
    let raw = fs::read_to_string(path)?;
    let fallback_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Imported Template");
    import_template_from_str(&raw, fallback_name)
}

/// Universal auto-detecting parser for UI & theme templates found on Google / GitHub:
/// - Windows Terminal / Gogh / iTerm2 JSON color schemes
/// - VS Code Color Theme JSON / JSONC
/// - Waybar / YASB / Zebar / Web CSS (`@define-color`, `--var`, `border-radius`, `font-family`)
/// - Alacritty `.toml` themes & LumeDesk `.toml` templates
/// - Base16 / Tinted-Theming `.yaml` / `.yml` / `.toml` / `.json`
/// - Any pasted Hex Palette snippet (`#RRGGBB` codes from Coolors / Lospec / webpages)
pub fn import_template_from_str(raw: &str, fallback_name: &str) -> Result<UiTemplate> {
    let trimmed = raw.trim().trim_start_matches('\u{feff}');
    if trimmed.is_empty() {
        return Err(AppError::Config("Template input is empty".into()));
    }

    // 1. Try JSON / JSONC (Windows Terminal, VS Code theme, Base16 JSON, LumeDesk JSON).
    let stripped_jsonc = strip_line_comments(trimmed);
    if (stripped_jsonc.starts_with('{') || stripped_jsonc.starts_with('['))
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&stripped_jsonc)
        && let Some(tpl) = try_from_json_value(&val, fallback_name)
    {
        return Ok(tpl);
    }

    // 2. Try TOML (LumeDesk template, full config.toml, Alacritty TOML, Base16 TOML).
    if let Ok(val) = toml::from_str::<toml::Value>(trimmed)
        && let Some(tpl) = try_from_toml_value(&val, fallback_name)
    {
        return Ok(tpl);
    }

    // 3. Try CSS (`@define-color`, `--bg`, `background-color:`, `border-radius:`, `font-family:`).
    if (trimmed.contains('@')
        || trimmed.contains("--")
        || trimmed.contains('{')
        || trimmed.contains("background"))
        && let Some(tpl) = try_from_css(trimmed, fallback_name)
    {
        return Ok(tpl);
    }

    // 4. Try Base16 / Tinted-Theming YAML (`base00: "1e1e2e"`).
    if trimmed.contains("base00")
        && let Some(tpl) = try_from_base16_yaml(trimmed, fallback_name)
    {
        return Ok(tpl);
    }

    // 5. Fallback: extract all `#RRGGBB` / `#RGB` hex codes from any pasted webpage/palette snippet!
    if let Some(tpl) = try_from_hex_palette(trimmed, fallback_name) {
        return Ok(tpl);
    }

    Err(AppError::Config(
        "Could not recognize template format (expected JSON, TOML, CSS, Base16 YAML, or #RRGGBB hex colors)".into(),
    ))
}

fn try_from_json_value(val: &serde_json::Value, fallback_name: &str) -> Option<UiTemplate> {
    // Unwrap array or `"schemes": [...]` wrapper used by Windows Terminal `settings.json`.
    if let Some(arr) = val.as_array() {
        return arr.first().and_then(|item| try_from_json_value(item, fallback_name));
    }
    let obj = val.as_object()?;
    if let Some(schemes) = obj.get("schemes").and_then(|s| s.as_array())
        && let Some(first) = schemes.first()
    {
        return try_from_json_value(first, fallback_name);
    }

    // Case A: Native LumeDesk JSON template.
    if obj.contains_key("bg_color") && obj.contains_key("accent_color") {
        if let Ok(mut tpl) = serde_json::from_value::<UiTemplate>(val.clone()) {
            if tpl.name.trim().is_empty() {
                tpl.name = fallback_name.to_string();
            }
            tpl.source_format = "LumeDesk JSON".into();
            return Some(tpl);
        }
    }

    let name = obj
        .get("name")
        .or_else(|| obj.get("scheme"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(fallback_name)
        .to_string();

    // Case B: VS Code Theme JSON (`"colors": { "editor.background": ... }`).
    if let Some(colors) = obj.get("colors").and_then(|c| c.as_object()) {
        let get_c = |keys: &[&str]| -> Option<String> {
            keys.iter().find_map(|&k| {
                colors
                    .get(k)
                    .and_then(|v| v.as_str())
                    .and_then(clean_hex_string)
            })
        };
        let bg = get_c(&[
            "statusBar.background",
            "titleBar.activeBackground",
            "editor.background",
            "sideBar.background",
        ])?;
        let surface = get_c(&[
            "sideBar.background",
            "editorWidget.background",
            "input.background",
        ])
        .unwrap_or_else(|| lighten_or_darken(&bg, 16));
        let fg = get_c(&[
            "editor.foreground",
            "foreground",
            "statusBar.foreground",
        ])
        .unwrap_or_else(|| auto_contrast_fg(&bg));
        let accent = get_c(&[
            "button.background",
            "activityBarBadge.background",
            "focusBorder",
            "textLink.foreground",
        ])
        .unwrap_or_else(|| "#38BDF8".into());
        let active_ws = get_c(&[
            "activityBarBadge.background",
            "tab.activeBorderTop",
            "progressBar.background",
        ])
        .unwrap_or_else(|| accent.clone());

        return Some(UiTemplate {
            name,
            source_format: "VS Code Theme JSON".into(),
            style: BarStyle::SegmentedIslands,
            ws_style: WorkspaceStyle::Numbers,
            bg_color: bg,
            surface_color: surface,
            fg_color: fg,
            accent_color: accent.clone(),
            active_ws_color: active_ws,
            border_color: accent,
            corner_radius: 10.0,
            margin_x: 12,
            margin_top: 6,
            ..UiTemplate::default()
        });
    }

    // Case C: Base16 JSON (`base00`..`base0F`).
    if let Some(b00) = obj.get("base00").and_then(|v| v.as_str()).and_then(clean_base16_hex) {
        let b01 = obj
            .get("base01")
            .and_then(|v| v.as_str())
            .and_then(clean_base16_hex)
            .unwrap_or_else(|| lighten_or_darken(&b00, 16));
        let b05 = obj
            .get("base05")
            .and_then(|v| v.as_str())
            .and_then(clean_base16_hex)
            .unwrap_or_else(|| auto_contrast_fg(&b00));
        let b0d = obj
            .get("base0D")
            .or_else(|| obj.get("base0d"))
            .and_then(|v| v.as_str())
            .and_then(clean_base16_hex)
            .unwrap_or_else(|| "#38BDF8".into());
        let b0e = obj
            .get("base0E")
            .or_else(|| obj.get("base0e"))
            .and_then(|v| v.as_str())
            .and_then(clean_base16_hex)
            .unwrap_or_else(|| b0d.clone());

        return Some(UiTemplate {
            name,
            source_format: "Base16 JSON".into(),
            style: BarStyle::SegmentedIslands,
            ws_style: WorkspaceStyle::Dots,
            bg_color: b00,
            surface_color: b01,
            fg_color: b05,
            accent_color: b0d.clone(),
            active_ws_color: b0e,
            border_color: b0d,
            corner_radius: 10.0,
            margin_x: 12,
            margin_top: 6,
            ..UiTemplate::default()
        });
    }

    // Case D: Windows Terminal / Gogh / iTerm2 Color Scheme JSON.
    let get_wt = |keys: &[&str]| -> Option<String> {
        keys.iter().find_map(|&k| {
            obj.get(k)
                .and_then(|v| v.as_str())
                .and_then(clean_hex_string)
        })
    };
    let bg = get_wt(&["background", "bg"])?;
    let fg = get_wt(&["foreground", "fg"]).unwrap_or_else(|| auto_contrast_fg(&bg));
    let accent = get_wt(&[
        "cyan",
        "brightCyan",
        "blue",
        "brightBlue",
        "cursorColor",
        "purple",
    ])
    .unwrap_or_else(|| "#38BDF8".into());
    let active_ws = get_wt(&[
        "blue",
        "purple",
        "brightPurple",
        "selectionBackground",
        "magenta",
    ])
    .unwrap_or_else(|| accent.clone());
    let surface = get_wt(&["black", "brightBlack", "selectionBackground"])
        .filter(|c| !c.eq_ignore_ascii_case(&bg))
        .unwrap_or_else(|| lighten_or_darken(&bg, 18));

    Some(UiTemplate {
        name,
        source_format: "Windows Terminal JSON".into(),
        style: BarStyle::SegmentedIslands,
        ws_style: WorkspaceStyle::Numbers,
        bg_color: bg,
        surface_color: surface,
        fg_color: fg,
        accent_color: accent.clone(),
        active_ws_color: active_ws,
        border_color: accent,
        corner_radius: 10.0,
        margin_x: 14,
        margin_top: 6,
        ..UiTemplate::default()
    })
}

fn try_from_toml_value(val: &toml::Value, fallback_name: &str) -> Option<UiTemplate> {
    let table = val.as_table()?;

    // Case A: Full LumeDesk `config.toml` containing `[bar]`.
    if let Some(bar_val) = table.get("bar")
        && let Ok(bar_cfg) = bar_val.clone().try_into::<BarConfig>()
    {
        let name = if bar_cfg.template_name.trim().is_empty() {
            fallback_name
        } else {
            &bar_cfg.template_name
        };
        return Some(UiTemplate::from_bar_config(&bar_cfg, name));
    }

    // Case B: Standalone LumeDesk `.toml` UI template.
    if table.contains_key("bg_color")
        && let Ok(mut tpl) = val.clone().try_into::<UiTemplate>()
    {
        if tpl.name.trim().is_empty() {
            tpl.name = fallback_name.to_string();
        }
        if tpl.source_format.trim().is_empty() {
            tpl.source_format = "LumeDesk TOML".into();
        }
        return Some(tpl);
    }

    // Case C: Alacritty `.toml` color theme (`[colors.primary]` + `[colors.normal]`).
    if let Some(colors) = table.get("colors").and_then(|c| c.as_table()) {
        let primary = colors.get("primary").and_then(|p| p.as_table())?;
        let bg = primary
            .get("background")
            .and_then(|v| v.as_str())
            .and_then(clean_base16_hex)?;
        let fg = primary
            .get("foreground")
            .and_then(|v| v.as_str())
            .and_then(clean_base16_hex)
            .unwrap_or_else(|| auto_contrast_fg(&bg));
        let normal = colors.get("normal").and_then(|n| n.as_table());
        let pick_norm = |keys: &[&str]| -> Option<String> {
            let n = normal?;
            keys.iter()
                .find_map(|&k| n.get(k).and_then(|v| v.as_str()).and_then(clean_base16_hex))
        };
        let accent = pick_norm(&["cyan", "blue", "magenta"]).unwrap_or_else(|| "#38BDF8".into());
        let active_ws = pick_norm(&["blue", "magenta", "green"]).unwrap_or_else(|| accent.clone());
        let surface = pick_norm(&["black"])
            .filter(|c| !c.eq_ignore_ascii_case(&bg))
            .unwrap_or_else(|| lighten_or_darken(&bg, 18));

        return Some(UiTemplate {
            name: fallback_name.to_string(),
            source_format: "Alacritty TOML".into(),
            style: BarStyle::FloatingPill,
            ws_style: WorkspaceStyle::Numbers,
            bg_color: bg,
            surface_color: surface,
            fg_color: fg,
            accent_color: accent.clone(),
            active_ws_color: active_ws,
            border_color: accent,
            corner_radius: 10.0,
            margin_x: 14,
            margin_top: 6,
            ..UiTemplate::default()
        });
    }

    // Case D: Base16 TOML (`base00`..`base0F` or `[palette]`).
    let pal = table
        .get("palette")
        .and_then(|p| p.as_table())
        .unwrap_or(table);
    if let Some(b00) = pal
        .get("base00")
        .and_then(|v| v.as_str())
        .and_then(clean_base16_hex)
    {
        let name = table
            .get("scheme")
            .or_else(|| table.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or(fallback_name)
            .to_string();
        let b01 = pal
            .get("base01")
            .and_then(|v| v.as_str())
            .and_then(clean_base16_hex)
            .unwrap_or_else(|| lighten_or_darken(&b00, 16));
        let b05 = pal
            .get("base05")
            .and_then(|v| v.as_str())
            .and_then(clean_base16_hex)
            .unwrap_or_else(|| auto_contrast_fg(&b00));
        let b0d = pal
            .get("base0D")
            .or_else(|| pal.get("base0d"))
            .and_then(|v| v.as_str())
            .and_then(clean_base16_hex)
            .unwrap_or_else(|| "#38BDF8".into());
        let b0e = pal
            .get("base0E")
            .or_else(|| pal.get("base0e"))
            .and_then(|v| v.as_str())
            .and_then(clean_base16_hex)
            .unwrap_or_else(|| b0d.clone());

        return Some(UiTemplate {
            name,
            source_format: "Base16 TOML".into(),
            style: BarStyle::SegmentedIslands,
            ws_style: WorkspaceStyle::Dots,
            bg_color: b00,
            surface_color: b01,
            fg_color: b05,
            accent_color: b0d.clone(),
            active_ws_color: b0e,
            border_color: b0d,
            corner_radius: 10.0,
            margin_x: 12,
            margin_top: 6,
            ..UiTemplate::default()
        });
    }

    None
}

fn try_from_css(raw: &str, fallback_name: &str) -> Option<UiTemplate> {
    let mut vars: HashMap<String, String> = HashMap::new();
    let mut font_family: Option<String> = None;
    let mut font_size: Option<f32> = None;
    let mut radius: Option<f32> = None;

    for line in raw.lines() {
        let l = line.trim().trim_end_matches(';');
        // Waybar GTK `@define-color bg #1e1e2e`
        if let Some(rest) = l.strip_prefix("@define-color ") {
            let mut parts = rest.split_whitespace();
            if let (Some(k), Some(v)) = (parts.next(), parts.next())
                && let Some(hex) = clean_hex_string(v)
            {
                vars.insert(k.to_ascii_lowercase(), hex);
            }
            continue;
        }

        if let Some((k_raw, v_raw)) = l.split_once(':') {
            let k = k_raw.trim().trim_start_matches("--").to_ascii_lowercase();
            let v = v_raw.trim();

            if k == "font-family" && font_family.is_none() {
                let first_fam = v
                    .split(',')
                    .next()
                    .unwrap_or(v)
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'');
                if !first_fam.is_empty() && !first_fam.eq_ignore_ascii_case("sans-serif") {
                    font_family = Some(first_fam.to_string());
                }
            } else if k == "font-size" && font_size.is_none() {
                if let Ok(px) = v.trim_end_matches("px").trim_end_matches("pt").trim().parse::<f32>()
                {
                    font_size = Some(px.clamp(9.0, 22.0));
                }
            } else if k == "border-radius" && radius.is_none() {
                let first_num = v.split_whitespace().next().unwrap_or(v);
                if let Ok(px) = first_num.trim_end_matches("px").trim().parse::<f32>() {
                    radius = Some(px.clamp(0.0, 22.0));
                }
            } else if let Some(hex) = extract_first_hex_or_rgb(v) {
                vars.entry(k).or_insert(hex);
            }
        }
    }

    if vars.is_empty() {
        return None;
    }

    let find_var = |candidates: &[&str]| -> Option<String> {
        for &cand in candidates {
            if let Some(v) = vars.get(cand) {
                return Some(v.clone());
            }
        }
        for &cand in candidates {
            if let Some((_, v)) = vars.iter().find(|(k, _)| k.contains(cand)) {
                return Some(v.clone());
            }
        }
        None
    };

    let bg = find_var(&[
        "bg",
        "background",
        "background-color",
        "base",
        "mantle",
        "crust",
        "surface0",
    ])
    .or_else(|| try_from_hex_palette(raw, fallback_name).map(|t| t.bg_color))?;

    let surface = find_var(&["surface", "surface0", "surface1", "card", "module-bg"])
        .unwrap_or_else(|| lighten_or_darken(&bg, 18));
    let fg = find_var(&["fg", "foreground", "text", "color", "subtext"])
        .unwrap_or_else(|| auto_contrast_fg(&bg));
    let accent = find_var(&[
        "accent",
        "primary",
        "blue",
        "mauve",
        "cyan",
        "lavender",
        "sky",
        "border-color",
    ])
    .unwrap_or_else(|| "#38BDF8".into());
    let active_ws = find_var(&["active", "secondary", "pink", "purple", "sapphire", "green"])
        .unwrap_or_else(|| accent.clone());

    let corner_radius = radius.unwrap_or(10.0);
    let style = if corner_radius >= 8.0 {
        BarStyle::SegmentedIslands
    } else if corner_radius > 0.0 {
        BarStyle::FloatingPill
    } else {
        BarStyle::DockedFull
    };

    Some(UiTemplate {
        name: fallback_name.to_string(),
        source_format: "Waybar / YASB CSS".into(),
        style,
        ws_style: WorkspaceStyle::Numbers,
        corner_radius,
        margin_x: if style == BarStyle::DockedFull { 0 } else { 12 },
        margin_top: if style == BarStyle::DockedFull { 0 } else { 6 },
        bg_color: bg,
        surface_color: surface,
        fg_color: fg,
        accent_color: accent.clone(),
        active_ws_color: active_ws,
        border_color: accent,
        font_family,
        font_size,
        ..UiTemplate::default()
    })
}

fn try_from_base16_yaml(raw: &str, fallback_name: &str) -> Option<UiTemplate> {
    let mut map: HashMap<String, String> = HashMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v
                .split('#')
                .next()
                .unwrap_or(v)
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .trim();
            map.insert(key, val.to_string());
        }
    }

    let b00 = clean_base16_hex(map.get("base00")?)?;
    let name = map
        .get("scheme")
        .or_else(|| map.get("name"))
        .filter(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| fallback_name.to_string());
    let b01 = map
        .get("base01")
        .and_then(|s| clean_base16_hex(s))
        .unwrap_or_else(|| lighten_or_darken(&b00, 16));
    let b05 = map
        .get("base05")
        .and_then(|s| clean_base16_hex(s))
        .unwrap_or_else(|| auto_contrast_fg(&b00));
    let b0d = map
        .get("base0d")
        .and_then(|s| clean_base16_hex(s))
        .unwrap_or_else(|| "#38BDF8".into());
    let b0e = map
        .get("base0e")
        .and_then(|s| clean_base16_hex(s))
        .unwrap_or_else(|| b0d.clone());

    Some(UiTemplate {
        name,
        source_format: "Base16 YAML".into(),
        style: BarStyle::SegmentedIslands,
        ws_style: WorkspaceStyle::Dots,
        bg_color: b00,
        surface_color: b01,
        fg_color: b05,
        accent_color: b0d.clone(),
        active_ws_color: b0e,
        border_color: b0d,
        corner_radius: 10.0,
        margin_x: 12,
        margin_top: 6,
        ..UiTemplate::default()
    })
}

fn try_from_hex_palette(raw: &str, fallback_name: &str) -> Option<UiTemplate> {
    let mut colors: Vec<[u8; 3]> = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let rest = &raw[i + 1..];
            let hex_len = rest
                .bytes()
                .take(8)
                .take_while(|c| c.is_ascii_hexdigit())
                .count();
            if (hex_len == 6 || hex_len == 8 || hex_len == 3)
                && let Some(rgb) = try_parse_hex_color(&rest[..hex_len])
                && !colors.contains(&rgb)
            {
                colors.push(rgb);
                i += 1 + hex_len;
                continue;
            }
        }
        i += 1;
    }

    if colors.len() < 2 {
        return None;
    }

    // Sort copy by perceptual luminance to assign background (darkest) and readable text.
    let mut by_lum = colors.clone();
    by_lum.sort_by(|a, b| luminance(*a).partial_cmp(&luminance(*b)).unwrap());
    let bg_rgb = by_lum[0];
    let bg = format_hex_color(bg_rgb);

    let fg_rgb = *by_lum.last().unwrap();
    let fg = if (luminance(fg_rgb) - luminance(bg_rgb)).abs() > 0.35 {
        format_hex_color(fg_rgb)
    } else {
        auto_contrast_fg(&bg)
    };

    // Pick most saturated remaining colors as accent and active workspace colors.
    let mut vibrant: Vec<[u8; 3]> = colors
        .into_iter()
        .filter(|&c| c != bg_rgb)
        .collect();
    vibrant.sort_by(|a, b| saturation(*b).partial_cmp(&saturation(*a)).unwrap());

    let accent = vibrant
        .first()
        .copied()
        .map(format_hex_color)
        .unwrap_or_else(|| "#38BDF8".into());
    let active_ws = vibrant
        .get(1)
        .copied()
        .map(format_hex_color)
        .unwrap_or_else(|| accent.clone());
    let surface = lighten_or_darken(&bg, 18);

    Some(UiTemplate {
        name: fallback_name.to_string(),
        source_format: "Hex Color Palette".into(),
        style: BarStyle::SegmentedIslands,
        ws_style: WorkspaceStyle::Numbers,
        bg_color: bg,
        surface_color: surface,
        fg_color: fg,
        accent_color: accent.clone(),
        active_ws_color: active_ws,
        border_color: accent,
        corner_radius: 10.0,
        margin_x: 12,
        margin_top: 6,
        ..UiTemplate::default()
    })
}

// ================================================================================================
// Saved Templates Library (`%USERPROFILE%\.config\lumedesk\templates\*.toml`)
// ================================================================================================

pub fn list_saved_templates() -> Vec<(PathBuf, UiTemplate)> {
    let Ok(dir) = AppConfig::templates_dir() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("toml") || e.eq_ignore_ascii_case("json"))
            && let Ok(tpl) = import_template_file(&path)
        {
            out.push((path, tpl));
        }
    }
    out.sort_by(|a, b| a.1.name.to_ascii_lowercase().cmp(&b.1.name.to_ascii_lowercase()));
    out
}

pub fn save_template_to_library(tpl: &UiTemplate) -> Result<PathBuf> {
    let dir = AppConfig::templates_dir()?;
    fs::create_dir_all(&dir)?;

    let slug: String = tpl
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let clean_slug = slug.trim_matches('-');
    let file_stem = if clean_slug.is_empty() {
        "custom-template"
    } else {
        clean_slug
    };

    let mut path = dir;
    path.push(format!("{file_stem}.toml"));
    let serialized = toml::to_string_pretty(tpl)?;
    fs::write(&path, serialized)?;
    Ok(path)
}

pub fn export_template_to_path(tpl: &UiTemplate, path: &Path) -> Result<()> {
    let is_json = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("json"));
    if is_json {
        let text = serde_json::to_string_pretty(tpl)
            .map_err(|e| AppError::Config(format!("JSON export failed: {e}")))?;
        fs::write(path, text)?;
    } else {
        let text = toml::to_string_pretty(tpl)?;
        fs::write(path, text)?;
    }
    Ok(())
}

// ================================================================================================
// Google Fonts (`.ttf` / `.otf`) Importer & DirectWrite Custom Font Collection Loader
// ================================================================================================

/// Copies a downloaded Google Font (`.ttf` / `.otf`) into `%USERPROFILE%\.config\lumedesk\fonts\`
/// and extracts its exact TrueType font family name via DirectWrite (`IDWriteFactory5`).
pub fn import_google_font_file(source_path: &Path) -> Result<(PathBuf, String)> {
    if !source_path.is_file() {
        return Err(AppError::Config("Selected font file does not exist".into()));
    }
    let fonts_dir = AppConfig::fonts_dir()?;
    fs::create_dir_all(&fonts_dir)?;

    let file_name = source_path
        .file_name()
        .ok_or_else(|| AppError::Config("Invalid font filename".into()))?;
    let mut dest_path = fonts_dir;
    dest_path.push(file_name);

    if dest_path != source_path {
        fs::copy(source_path, &dest_path)?;
    }

    // SAFETY: Queries font family name cleanly via DirectWrite.
    let family = unsafe {
        let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        load_dwrite_custom_font(&dwrite, &dest_path)
            .map(|(_, fam)| fam)
            .unwrap_or_else(|| {
                source_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Segoe UI")
                    .split('-')
                    .next()
                    .unwrap_or("Segoe UI")
                    .to_string()
            })
    };

    Ok((dest_path, family))
}

/// Loads a single `.ttf`/`.otf` file into an isolated DirectWrite `IDWriteFontCollection`
/// and returns `(collection, primary_family_name)` without modifying Windows system fonts.
pub fn load_dwrite_custom_font(
    dwrite: &IDWriteFactory,
    font_path: &Path,
) -> Option<(IDWriteFontCollection, String)> {
    if !font_path.is_file() {
        return None;
    }

    let mut wide_path: Vec<u16> = font_path.to_string_lossy().encode_utf16().collect();
    wide_path.push(0);

    // SAFETY: Uses Windows 10/11 `IDWriteFactory5` to construct an in-process font collection.
    unsafe {
        let factory5: IDWriteFactory5 = dwrite.cast().ok()?;
        let font_file = factory5
            .CreateFontFileReference(PCWSTR(wide_path.as_ptr()), None)
            .ok()?;
        let builder = factory5.CreateFontSetBuilder().ok()?;
        builder.AddFontFile(&font_file).ok()?;
        let font_set = builder.CreateFontSet().ok()?;
        let collection1 = factory5.CreateFontCollectionFromFontSet(&font_set).ok()?;

        let family_obj = collection1.GetFontFamily(0).ok()?;
        let names = family_obj.GetFamilyNames().ok()?;
        let len = names.GetStringLength(0).ok()? as usize;
        let mut name_buf = vec![0u16; len + 1];
        names.GetString(0, &mut name_buf).ok()?;
        let family_name = String::from_utf16_lossy(&name_buf[..len]);

        let base_collection: IDWriteFontCollection = collection1.cast().ok()?;
        Some((base_collection, family_name))
    }
}

// ================================================================================================
// Color & String Helpers
// ================================================================================================

fn strip_line_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for line in input.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn clean_hex_string(s: &str) -> Option<String> {
    let t = s.trim().trim_matches('"').trim_matches('\'').trim();
    if t.starts_with('#') {
        try_parse_hex_color(t).map(format_hex_color)
    } else if let Some(rest) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        try_parse_hex_color(rest).map(format_hex_color)
    } else {
        None
    }
}

fn clean_base16_hex(s: &str) -> Option<String> {
    let t = s
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .trim_start_matches('#')
        .trim_start_matches("0x")
        .trim_start_matches("0X");
    try_parse_hex_color(t).map(format_hex_color)
}

fn extract_first_hex_or_rgb(val: &str) -> Option<String> {
    if let Some(idx) = val.find('#') {
        let rest = &val[idx + 1..];
        let len = rest
            .bytes()
            .take(8)
            .take_while(|c| c.is_ascii_hexdigit())
            .count();
        if (len == 6 || len == 8 || len == 3)
            && let Some(rgb) = try_parse_hex_color(&rest[..len])
        {
            return Some(format_hex_color(rgb));
        }
    }

    // Parse `rgb(r, g, b)` / `rgba(r, g, b, a)` in CSS templates.
    let lower = val.to_ascii_lowercase();
    if let Some(start) = lower.find("rgb")
        && let Some(open) = val[start..].find('(')
        && let Some(close) = val[start + open..].find(')')
    {
        let inside = &val[start + open + 1..start + open + close];
        let nums: Vec<u8> = inside
            .split(',')
            .take(3)
            .filter_map(|p| p.trim().parse::<f32>().ok().map(|v| v.clamp(0.0, 255.0) as u8))
            .collect();
        if nums.len() == 3 {
            return Some(format_hex_color([nums[0], nums[1], nums[2]]));
        }
    }
    None
}

fn normalize_hex(hex: &str, fallback: &str) -> String {
    try_parse_hex_color(hex)
        .or_else(|| try_parse_hex_color(fallback))
        .map(format_hex_color)
        .unwrap_or_else(|| "#0F172A".into())
}

fn luminance([r, g, b]: [u8; 3]) -> f32 {
    (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0
}

fn saturation([r, g, b]: [u8; 3]) -> f32 {
    let max = r.max(g).max(b) as f32;
    let min = r.min(g).min(b) as f32;
    if max <= 1.0 {
        0.0
    } else {
        (max - min) / max
    }
}

fn auto_contrast_fg(bg_hex: &str) -> String {
    let rgb = parse_hex_color(bg_hex);
    if luminance(rgb) > 0.55 {
        "#0F172A".into()
    } else {
        "#F8FAFC".into()
    }
}

fn lighten_or_darken(hex: &str, delta: i16) -> String {
    let [r, g, b] = parse_hex_color(hex);
    let dir: i16 = if luminance([r, g, b]) > 0.5 {
        -delta
    } else {
        delta
    };
    let adj = |v: u8| (v as i16 + dir).clamp(0, 255) as u8;
    format_hex_color([adj(r), adj(g), adj(b)])
}

#[cfg(test)]
mod tests {
    use super::import_template_from_str;
    use crate::config::BarStyle;

    #[test]
    fn imports_windows_terminal_json_scheme() {
        let wt = r##"{
            "name": "Catppuccin Mocha",
            "background": "#1E1E2E",
            "foreground": "#CDD6F4",
            "cyan": "#89DCEB",
            "purple": "#CBA6F7"
        }"##;
        let tpl = import_template_from_str(wt, "fallback").expect("parse WT JSON");
        assert_eq!(tpl.name, "Catppuccin Mocha");
        assert_eq!(tpl.bg_color, "#1E1E2E");
        assert_eq!(tpl.fg_color, "#CDD6F4");
        assert_eq!(tpl.accent_color, "#89DCEB");
    }

    #[test]
    fn imports_waybar_yasb_css_template() {
        let css = r##"
            @define-color bg #1a1b26;
            @define-color fg #c0caf5;
            @define-color accent #7aa2f7;
            * {
                font-family: "JetBrains Mono", monospace;
                font-size: 14px;
                border-radius: 12px;
            }
        "##;
        let tpl = import_template_from_str(css, "Tokyo Waybar").expect("parse CSS");
        assert_eq!(tpl.bg_color, "#1A1B26");
        assert_eq!(tpl.accent_color, "#7AA2F7");
        assert_eq!(tpl.style, BarStyle::SegmentedIslands);
        assert_eq!(tpl.font_family.as_deref(), Some("JetBrains Mono"));
    }

    #[test]
    fn imports_base16_yaml_without_hashes() {
        let yaml = r#"
scheme: "Dracula"
base00: "282936"
base01: "3a3c4e"
base05: "e9e9f4"
base0D: "62d6e8"
base0E: "b45bcf"
"#;
        let tpl = import_template_from_str(yaml, "Dracula").expect("parse Base16 YAML");
        assert_eq!(tpl.name, "Dracula");
        assert_eq!(tpl.bg_color, "#282936");
        assert_eq!(tpl.accent_color, "#62D6E8");
    }

    #[test]
    fn imports_raw_hex_palette_copied_from_google() {
        let snippet = "Coolors palette: #0d1117, #161b22, #58a6ff, #f78166, #e6edf3";
        let tpl = import_template_from_str(snippet, "GitHub Dark").expect("parse hex palette");
        assert_eq!(tpl.bg_color, "#0D1117");
        assert_eq!(tpl.fg_color, "#E6EDF3");
    }
}
