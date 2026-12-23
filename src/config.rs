use std::env;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE,
    REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW,
};
use windows::core::{PCWSTR, w};

use crate::error::{AppError, Result};

const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const STARTUP_APPROVED_SUBKEY: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
const EXPLORER_SERIALIZE_SUBKEY: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Serialize");
const STARTUP_DELAY_VALUE_NAME: PCWSTR = w!("StartupDelayInMSec");
const STARTUP_VALUE_NAME: PCWSTR = w!("LumeDesk");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SystemConfig {
    /// Automatically launch LumeDesk daemon at Windows sign-in (`true` by default so live
    /// wallpapers persist seamlessly across laptop restarts).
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

/// Visual theme configuration styling the on-demand Settings GUI and Quick Launcher (`Alt+Space`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub template_name: String,
    pub bg_color: String,
    pub surface_color: String,
    pub fg_color: String,
    pub accent_color: String,
    pub border_color: String,
    pub corner_radius: f32,
    pub font_family: String,
    pub font_size: f32,
    pub custom_font_path: Option<PathBuf>,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            template_name: "Slate Cyan".into(),
            bg_color: "#0F172A".into(),
            surface_color: "#1E293B".into(),
            fg_color: "#F1F5F9".into(),
            accent_color: "#38BDF8".into(),
            border_color: "#38BDF8".into(),
            corner_radius: 10.0,
            font_family: "Segoe UI".into(),
            font_size: 13.5,
            custom_font_path: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct KeybindingsConfig {
    pub open_launcher: String,
    pub toggle_wallpaper_pause: String,
    pub reload_config: String,
}

impl Default for KeybindingsConfig {
    fn default() -> Self {
        Self {
            open_launcher: "Alt+Space".into(),
            toggle_wallpaper_pause: "Alt+P".into(),
            reload_config: "Alt+Shift+R".into(),
        }
    }
}

/// Unified LumeDesk configuration persisted at `%USERPROFILE%\.config\lumedesk\config.toml`.
/// Legacy `[tiling]` and `[bar]` sections from v0.1 are ignored automatically during deserialization.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppConfig {
    pub system: SystemConfig,
    pub wallpaper: WallpaperConfig,
    pub theme: ThemeConfig,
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
        self.theme.corner_radius = self.theme.corner_radius.clamp(0.0, 20.0);
        self.theme.font_size = self.theme.font_size.clamp(9.0, 24.0);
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
        let header = "# LumeDesk Configuration\n# Edit here or via `lumedesk.exe --gui` (Apply & Reload).\n\n";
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

        // Clear any Windows Task Manager "Disabled at Startup" override for LumeDesk so
        // sign-in launch is never silently skipped.
        clear_startup_approved_block();
        // Disable Windows Explorer's artificial 10–60s startup throttle (`StartupDelayInMSec = 0`)
        // so the live wallpaper appears immediately after restart/sign-in.
        disable_explorer_startup_delay();
    } else {
        // SAFETY: Deletes the `LumeDesk` startup entry if present.
        unsafe {
            let _ = RegDeleteValueW(hkey, STARTUP_VALUE_NAME);
        }
    }

    Ok(())
}

fn clear_startup_approved_block() {
    let mut hkey = HKEY::default();
    // SAFETY: Best-effort cleanup of per-user `StartupApproved\Run\LumeDesk` override.
    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            STARTUP_APPROVED_SUBKEY,
            Some(0),
            KEY_SET_VALUE,
            &mut hkey,
        )
        .is_ok()
        {
            let _guard = RegKeyGuard(hkey);
            let _ = RegDeleteValueW(hkey, STARTUP_VALUE_NAME);
        }
    }
}

fn disable_explorer_startup_delay() {
    let mut hkey = HKEY::default();
    // SAFETY: Sets per-user `HKCU\...\Explorer\Serialize\StartupDelayInMSec = 0` (DWORD).
    unsafe {
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            EXPLORER_SERIALIZE_SUBKEY,
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
        .is_ok()
        {
            let _guard = RegKeyGuard(hkey);
            let zero: [u8; 4] = 0u32.to_le_bytes();
            let _ = RegSetValueExW(
                hkey,
                STARTUP_DELAY_VALUE_NAME,
                Some(0),
                REG_DWORD,
                Some(&zero),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AppConfig, format_hex_color, parse_hex_color};

    #[test]
    fn default_config_enables_startup_and_roundtrips() {
        let cfg = AppConfig::default();
        assert!(cfg.system.run_on_startup);
        let text = toml::to_string_pretty(&cfg).expect("serialize default config");
        let parsed: AppConfig = toml::from_str(&text).expect("parse serialized config");
        assert!(parsed.system.run_on_startup);
        assert_eq!(parsed.wallpaper.fps_cap, 30);
        assert_eq!(parsed.theme.template_name, "Slate Cyan");
    }

    #[test]
    fn hex_color_roundtrip_and_shorthand() {
        assert_eq!(parse_hex_color("#38BDF8"), [56, 189, 248]);
        assert_eq!(parse_hex_color("#FFF"), [255, 255, 255]);
        assert_eq!(format_hex_color([56, 189, 248]), "#38BDF8");
    }
}
