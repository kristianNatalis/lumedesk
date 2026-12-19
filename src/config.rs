use std::env;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::{PCWSTR, w};

use crate::error::{AppError, Result};

const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const STARTUP_VALUE_NAME: PCWSTR = w!("LumeDesk");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TilingLayout {
    #[default]
    Bsp,
    MasterStack,
}

impl TilingLayout {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bsp => "BSP",
            Self::MasterStack => "STACK",
        }
    }
}

/// Visual layout geometry for the Top Status Bar (customizable via UI Templates).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BarStyle {
    #[default]
    DockedFull,
    FloatingPill,
    SegmentedIslands,
}

impl BarStyle {
    pub fn label(self) -> &'static str {
        match self {
            Self::DockedFull => "Docked Full-Width",
            Self::FloatingPill => "Floating Rounded Pill",
            Self::SegmentedIslands => "3 Segmented Islands (YASB / Hyprland)",
        }
    }
}

/// Workspace indicator glyph style for Virtual Workspaces 1..=9.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceStyle {
    #[default]
    Numbers,
    Roman,
    Dots,
    Kanji,
}

impl WorkspaceStyle {
    pub fn format_ws(self, ws_one_based: usize, is_active: bool, is_occupied: bool) -> String {
        match self {
            Self::Numbers => ws_one_based.to_string(),
            Self::Roman => match ws_one_based {
                1 => "I",
                2 => "II",
                3 => "III",
                4 => "IV",
                5 => "V",
                6 => "VI",
                7 => "VII",
                8 => "VIII",
                _ => "IX",
            }
            .to_string(),
            Self::Dots => {
                if is_active {
                    "●".to_string()
                } else if is_occupied {
                    "◉".to_string()
                } else {
                    "○".to_string()
                }
            }
            Self::Kanji => match ws_one_based {
                1 => "一",
                2 => "二",
                3 => "三",
                4 => "四",
                5 => "五",
                6 => "六",
                7 => "七",
                8 => "八",
                _ => "九",
            }
            .to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SystemConfig {
    /// Automatically launch LumeDesk daemon at Windows sign-in (`true` by default so live
    /// wallpapers and ricing persist across laptop restarts out of the box).
    pub run_on_startup: bool,
}

impl Default for SystemConfig {
    fn default() -> Self {
        Self {
            run_on_startup: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WallpaperConfig {
    pub enabled: bool,
    pub video_path: Option<PathBuf>,
    pub fps_cap: u32,
    pub muted: bool,
    pub auto_pause: bool,
    pub span_all_monitors: bool,
}

impl Default for WallpaperConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            video_path: None,
            fps_cap: 30,
            muted: true,
            auto_pause: true,
            span_all_monitors: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TilingConfig {
    pub enabled: bool,
    pub layout: TilingLayout,
    pub inner_gap: i32,
    pub outer_gap: i32,
    pub master_ratio: f32,
    pub ignore_apps: Vec<String>,
    pub ignore_classes: Vec<String>,
}

impl Default for TilingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            layout: TilingLayout::Bsp,
            inner_gap: 8,
            outer_gap: 10,
            master_ratio: 0.55,
            ignore_apps: vec![
                "lumedesk.exe".into(),
                "Taskmgr.exe".into(),
                "CalculatorApp.exe".into(),
                "SnippingTool.exe".into(),
                "ScreenClippingHost.exe".into(),
                "LockApp.exe".into(),
                "SearchHost.exe".into(),
                "StartMenuExperienceHost.exe".into(),
                "ShellExperienceHost.exe".into(),
            ],
            ignore_classes: vec![
                "Progman".into(),
                "WorkerW".into(),
                "Shell_TrayWnd".into(),
                "Shell_SecondaryTrayWnd".into(),
                "#32770".into(),
            ],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BarConfig {
    pub enabled: bool,
    pub template_name: String,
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
    pub font_family: String,
    pub font_size: f32,
    pub custom_font_path: Option<PathBuf>,
    pub update_interval_secs: u64,
}

impl Default for BarConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            template_name: "Slate Cyan".into(),
            style: BarStyle::DockedFull,
            ws_style: WorkspaceStyle::Numbers,
            height: 32,
            opacity: 235,
            corner_radius: 8.0,
            border_width: 1.0,
            margin_x: 12,
            margin_top: 6,
            bg_color: "#0F172A".into(),
            surface_color: "#1E293B".into(),
            fg_color: "#F1F5F9".into(),
            accent_color: "#38BDF8".into(),
            active_ws_color: "#0EA5E9".into(),
            border_color: "#38BDF8".into(),
            font_family: "Segoe UI".into(),
            font_size: 13.0,
            custom_font_path: None,
            update_interval_secs: 2,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct KeybindingsConfig {
    pub focus_left: String,
    pub focus_down: String,
    pub focus_up: String,
    pub focus_right: String,
    pub close_window: String,
    pub toggle_floating: String,
    pub open_launcher: String,
    pub toggle_wallpaper_pause: String,
    pub reload_config: String,
}

impl Default for KeybindingsConfig {
    fn default() -> Self {
        Self {
            focus_left: "Alt+H".into(),
            focus_down: "Alt+J".into(),
            focus_up: "Alt+K".into(),
            focus_right: "Alt+L".into(),
            close_window: "Alt+Q".into(),
            toggle_floating: "Alt+F".into(),
            open_launcher: "Alt+Space".into(),
            toggle_wallpaper_pause: "Alt+P".into(),
            reload_config: "Alt+Shift+R".into(),
        }
    }
}

/// Unified LumeDesk configuration persisted at `%USERPROFILE%\.config\lumedesk\config.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppConfig {
    pub system: SystemConfig,
    pub wallpaper: WallpaperConfig,
    pub tiling: TilingConfig,
    pub bar: BarConfig,
    pub keybindings: KeybindingsConfig,
}

impl AppConfig {
    /// Returns `%USERPROFILE%\.config\lumedesk\config.toml`.
    pub fn config_path() -> Result<PathBuf> {
        if let Some(profile) = env::var_os("USERPROFILE") {
            let mut path = PathBuf::from(profile);
            path.push(".config");
            path.push("lumedesk");
            path.push("config.toml");
            return Ok(path);
        }

        let mut exe_dir = env::current_exe()?
            .parent()
            .ok_or_else(|| AppError::Config("Unable to resolve executable directory".into()))?
            .to_path_buf();
        exe_dir.push("config.toml");
        Ok(exe_dir)
    }

    /// Returns `%USERPROFILE%\.config\lumedesk`.
    pub fn config_dir() -> Result<PathBuf> {
        let path = Self::config_path()?;
        path.parent()
            .map(PathBuf::from)
            .ok_or_else(|| AppError::Config("Invalid config parent directory".into()))
    }

    /// Returns `%USERPROFILE%\.config\lumedesk\templates`.
    pub fn templates_dir() -> Result<PathBuf> {
        let mut dir = Self::config_dir()?;
        dir.push("templates");
        Ok(dir)
    }

    /// Returns `%USERPROFILE%\.config\lumedesk\fonts`.
    pub fn fonts_dir() -> Result<PathBuf> {
        let mut dir = Self::config_dir()?;
        dir.push("fonts");
        Ok(dir)
    }

    /// Clamps numeric fields to safe ranges so manual or imported edits never misbehave.
    pub fn sanitize(&mut self) {
        self.wallpaper.fps_cap = self.wallpaper.fps_cap.clamp(5, 144);
        self.tiling.inner_gap = self.tiling.inner_gap.clamp(0, 64);
        self.tiling.outer_gap = self.tiling.outer_gap.clamp(0, 80);
        self.tiling.master_ratio = self.tiling.master_ratio.clamp(0.25, 0.80);
        self.bar.height = self.bar.height.clamp(22, 64);
        self.bar.opacity = self.bar.opacity.clamp(80, 255);
        self.bar.corner_radius = self.bar.corner_radius.clamp(0.0, 24.0);
        self.bar.border_width = self.bar.border_width.clamp(0.0, 4.0);
        self.bar.margin_x = self.bar.margin_x.clamp(0, 80);
        self.bar.margin_top = self.bar.margin_top.clamp(0, 32);
        self.bar.font_size = self.bar.font_size.clamp(9.0, 24.0);
        self.bar.update_interval_secs = self.bar.update_interval_secs.clamp(1, 30);
    }

    /// Loads `config.toml`, creating a default file automatically if it does not exist yet.
    pub fn load_or_create() -> Self {
        let Ok(path) = Self::config_path() else {
            return Self::default();
        };

        if !path.is_file() {
            let cfg = Self::default();
            let _ = cfg.save();
            return cfg;
        }

        let Ok(contents) = fs::read_to_string(&path) else {
            return Self::default();
        };

        let mut cfg: Self = toml::from_str(&contents).unwrap_or_default();
        cfg.sanitize();
        cfg
    }

    /// Writes `config.toml` cleanly to `%USERPROFILE%\.config\lumedesk\config.toml`.
    pub fn save(&self) -> Result<()> {
        let path = Self::config_path()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut copy = self.clone();
        copy.sanitize();
        let body = toml::to_string_pretty(&copy)?;
        let header = "# LumeDesk Unified Configuration\n# Edit here or via `lumedesk.exe --gui` (Apply & Reload).\n\n";
        fs::write(&path, format!("{header}{body}"))?;
        Ok(())
    }
}

/// Parses `#RRGGBB` or `#RGB` hex strings into `[r, g, b]` bytes.
pub fn parse_hex_color(hex: &str) -> [u8; 3] {
    try_parse_hex_color(hex).unwrap_or([15, 23, 42])
}

/// Strict `#RRGGBB` / `#RGB` parser returning `None` if invalid.
pub fn try_parse_hex_color(hex: &str) -> Option<[u8; 3]> {
    let trimmed = hex.trim().trim_start_matches('#');
    if trimmed.len() == 6 || trimmed.len() == 8 {
        let r = u8::from_str_radix(&trimmed[0..2], 16).ok()?;
        let g = u8::from_str_radix(&trimmed[2..4], 16).ok()?;
        let b = u8::from_str_radix(&trimmed[4..6], 16).ok()?;
        return Some([r, g, b]);
    }
    if trimmed.len() == 3 {
        let r = u8::from_str_radix(&trimmed[0..1], 16).ok()? * 17;
        let g = u8::from_str_radix(&trimmed[1..2], 16).ok()? * 17;
        let b = u8::from_str_radix(&trimmed[2..3], 16).ok()? * 17;
        return Some([r, g, b]);
    }
    None
}

/// Formats `[r, g, b]` into an uppercase `#RRGGBB` string.
pub fn format_hex_color(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

/// RAII wrapper ensuring Win32 `HKEY` handles are always closed cleanly.
struct RegKeyGuard(HKEY);

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes a valid registry handle opened by this guard.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

/// Checks whether `LumeDesk` is registered under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub fn is_run_on_startup_enabled() -> bool {
    let mut hkey = HKEY::default();
    // SAFETY: Read-only registry open & query on `HKEY_CURRENT_USER`.
    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            Some(0),
            KEY_QUERY_VALUE,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let _guard = RegKeyGuard(hkey);

        let mut data_len: u32 = 0;
        RegQueryValueExW(
            hkey,
            STARTUP_VALUE_NAME,
            None,
            None,
            None,
            Some(&mut data_len),
        )
        .is_ok()
            && data_len > 0
    }
}

/// Enables or disables automatic launch at Windows sign-in via `HKCU\...\Run\LumeDesk`.
/// Passes `--autostart` so cold-boot launches run silently with extended shell readiness retries.
pub fn set_run_on_startup(enabled: bool) -> Result<()> {
    let mut hkey = HKEY::default();
    // SAFETY: Creates or opens the standard per-user Windows Run key.
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
        .ok()?;
    }
    let _guard = RegKeyGuard(hkey);

    if enabled {
        let exe_path = env::current_exe()?;
        let command = format!("\"{}\" --autostart", exe_path.display());
        let mut wide: Vec<u16> = command.encode_utf16().collect();
        wide.push(0);

        // SAFETY: `wide` is a null-terminated UTF-16 byte buffer for `REG_SZ`.
        let byte_slice =
            unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };

        // SAFETY: Writes the null-terminated UTF-16 string to `HKCU\...\Run\LumeDesk`.
        unsafe {
            RegSetValueExW(
                hkey,
                STARTUP_VALUE_NAME,
                Some(0),
                REG_SZ,
                Some(byte_slice),
            )
            .ok()?;
        }
    } else {
        // SAFETY: Deletes the `LumeDesk` startup entry if present.
        unsafe {
            let _ = RegDeleteValueW(hkey, STARTUP_VALUE_NAME);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{AppConfig, BarStyle, TilingLayout, format_hex_color, parse_hex_color};

    #[test]
    fn default_config_enables_startup_and_roundtrips() {
        let cfg = AppConfig::default();
        assert!(cfg.system.run_on_startup);
        let text = toml::to_string_pretty(&cfg).expect("serialize default config");
        let parsed: AppConfig = toml::from_str(&text).expect("parse serialized config");
        assert!(parsed.system.run_on_startup);
        assert_eq!(parsed.wallpaper.fps_cap, 30);
        assert_eq!(parsed.tiling.layout, TilingLayout::Bsp);
        assert_eq!(parsed.bar.style, BarStyle::DockedFull);
    }

    #[test]
    fn hex_color_roundtrip_and_shorthand() {
        assert_eq!(parse_hex_color("#38BDF8"), [56, 189, 248]);
        assert_eq!(parse_hex_color("#FFF"), [255, 255, 255]);
        assert_eq!(format_hex_color([56, 189, 248]), "#38BDF8");
    }
}
