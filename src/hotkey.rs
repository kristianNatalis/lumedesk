use std::collections::HashMap;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VK_0, VK_1, VK_9, VK_A, VK_ESCAPE, VK_F1, VK_RETURN, VK_SPACE, VK_TAB,
    VK_Z,
};

use crate::config::KeybindingsConfig;
use crate::error::debug_log;

/// Logical actions triggered by global Win32 `WM_HOTKEY` messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    FocusLeft,
    FocusDown,
    FocusUp,
    FocusRight,
    SwitchWorkspace(usize),
    MoveToWorkspace(usize),
    CloseWindow,
    ToggleFloating,
    ToggleLauncher,
    ToggleWallpaperPause,
    ReloadConfig,
}

/// Manages global Win32 hotkeys bound to `EventBridgeWindow` and automatically unregisters on Drop.
pub struct HotkeyManager {
    hwnd: HWND,
    actions: HashMap<i32, HotkeyAction>,
}

impl HotkeyManager {
    pub fn register_all(hwnd: HWND, cfg: &KeybindingsConfig) -> Self {
        let mut mgr = Self {
            hwnd,
            actions: HashMap::new(),
        };
        mgr.reload(cfg);
        mgr
    }

    /// Re-registers all hotkeys from the latest `[keybindings]` config section.
    pub fn reload(&mut self, cfg: &KeybindingsConfig) {
        self.unregister_all();

        let mut next_id: i32 = 100;
        let mut bind = |spec: &str, fallback: &str, action: HotkeyAction| {
            let parsed = parse_hotkey(spec).or_else(|| parse_hotkey(fallback));
            if let Some((mods, vk)) = parsed {
                let id = next_id;
                next_id += 1;
                // SAFETY: Registers global hotkey attached to our owned hidden `hwnd`.
                let ok = unsafe { RegisterHotKey(Some(self.hwnd), id, mods | MOD_NOREPEAT, vk) };
                if ok.is_ok() {
                    self.actions.insert(id, action);
                } else {
                    debug_log(&format!(
                        "Could not register hotkey '{spec}' (already claimed by another app)"
                    ));
                }
            }
        };

        bind(&cfg.focus_left, "Alt+H", HotkeyAction::FocusLeft);
        bind(&cfg.focus_down, "Alt+J", HotkeyAction::FocusDown);
        bind(&cfg.focus_up, "Alt+K", HotkeyAction::FocusUp);
        bind(&cfg.focus_right, "Alt+L", HotkeyAction::FocusRight);
        bind(&cfg.close_window, "Alt+Q", HotkeyAction::CloseWindow);
        bind(&cfg.toggle_floating, "Alt+F", HotkeyAction::ToggleFloating);
        bind(&cfg.open_launcher, "Alt+Space", HotkeyAction::ToggleLauncher);
        bind(
            &cfg.toggle_wallpaper_pause,
            "Alt+P",
            HotkeyAction::ToggleWallpaperPause,
        );
        bind(&cfg.reload_config, "Alt+Shift+R", HotkeyAction::ReloadConfig);

        // Virtual Workspaces 1..=9 (`Alt + 1..9` switch, `Alt + Shift + 1..9` move active window).
        for ws in 1usize..=9 {
            let vk = VK_1.0 as u32 + (ws as u32 - 1);

            let switch_id = next_id;
            next_id += 1;
            // SAFETY: Registers `Alt + <1..9>` global hotkey.
            if unsafe { RegisterHotKey(Some(self.hwnd), switch_id, MOD_ALT | MOD_NOREPEAT, vk) }
                .is_ok()
            {
                self.actions
                    .insert(switch_id, HotkeyAction::SwitchWorkspace(ws));
            }

            let move_id = next_id;
            next_id += 1;
            // SAFETY: Registers `Alt + Shift + <1..9>` global hotkey.
            if unsafe {
                RegisterHotKey(
                    Some(self.hwnd),
                    move_id,
                    MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
                    vk,
                )
            }
            .is_ok()
            {
                self.actions
                    .insert(move_id, HotkeyAction::MoveToWorkspace(ws));
            }
        }

        debug_log(&format!(
            "Registered {} global hotkeys",
            self.actions.len()
        ));
    }

    pub fn resolve(&self, hotkey_id: i32) -> Option<HotkeyAction> {
        self.actions.get(&hotkey_id).copied()
    }

    pub fn unregister_all(&mut self) {
        for &id in self.actions.keys() {
            // SAFETY: Unregisters hotkey previously registered on `self.hwnd`.
            unsafe {
                let _ = UnregisterHotKey(Some(self.hwnd), id);
            }
        }
        self.actions.clear();
    }
}

impl Drop for HotkeyManager {
    fn drop(&mut self) {
        self.unregister_all();
    }
}

/// Parses human-readable hotkey specs like `"Alt+H"`, `"Alt+Shift+R"`, `"Alt+Space"`, `"Ctrl+Alt+P"`.
pub fn parse_hotkey(spec: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut key_token: Option<&str> = None;

    for raw in spec.split('+') {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        match token.to_ascii_lowercase().as_str() {
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "win" | "super" | "meta" => mods |= MOD_WIN,
            _ => key_token = Some(token),
        }
    }

    let vk = parse_vk(key_token?)?;
    Some((mods, vk))
}

fn parse_vk(token: &str) -> Option<u32> {
    let upper = token.to_ascii_uppercase();
    match upper.as_str() {
        "SPACE" => Some(VK_SPACE.0 as u32),
        "ENTER" | "RETURN" => Some(VK_RETURN.0 as u32),
        "TAB" => Some(VK_TAB.0 as u32),
        "ESC" | "ESCAPE" => Some(VK_ESCAPE.0 as u32),
        _ if upper.len() == 1 => {
            let b = upper.as_bytes()[0];
            if b.is_ascii_uppercase() {
                Some(VK_A.0 as u32 + (b - b'A') as u32).filter(|&v| v <= VK_Z.0 as u32)
            } else if b.is_ascii_digit() {
                Some(VK_0.0 as u32 + (b - b'0') as u32).filter(|&v| v <= VK_9.0 as u32)
            } else {
                None
            }
        }
        _ if upper.starts_with('F') => {
            let n: u32 = upper[1..].parse().ok()?;
            if (1..=12).contains(&n) {
                Some(VK_F1.0 as u32 + (n - 1))
            } else {
                None
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::parse_hotkey;
    use windows::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, MOD_SHIFT, VK_R, VK_SPACE};

    #[test]
    fn parses_standard_hotkeys() {
        let (mods, vk) = parse_hotkey("Alt+Space").expect("Alt+Space");
        assert_eq!(mods, MOD_ALT);
        assert_eq!(vk, VK_SPACE.0 as u32);

        let (mods2, vk2) = parse_hotkey("Alt+Shift+R").expect("Alt+Shift+R");
        assert_eq!(mods2, MOD_ALT | MOD_SHIFT);
        assert_eq!(vk2, VK_R.0 as u32);
    }
}
