use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use muda::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::error::{AppError, Result};
use crate::wallpaper::WM_APP_MENU_EVENT;

/// Strongly typed actions dispatched from the LumeDesk System Tray menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    OpenSettingsGui,
    OpenLauncher,
    ToggleWallpaperPause,
    ToggleRunOnStartup,
    ReloadConfig,
    Exit,
}

/// Zero-polling native Windows System Tray controller.
pub struct TrayController {
    _tray_icon: TrayIcon,
    events: Arc<Mutex<VecDeque<MenuEvent>>>,

    open_gui_id: MenuId,
    open_launcher_id: MenuId,
    pause_wp_item: MenuItem,
    startup_item: CheckMenuItem,
    reload_id: MenuId,
    exit_id: MenuId,
}

impl TrayController {
    pub fn new(run_on_startup: bool, event_bridge_hwnd: isize) -> Result<Self> {
        let menu = Menu::new();

        let open_gui_item = MenuItem::new("Open Settings & UI Templates...", true, None);
        let open_launcher_item = MenuItem::new("Quick Launcher (Alt+Space)", true, None);
        let pause_wp_item = MenuItem::new("Pause / Resume Wallpaper", true, None);
        let startup_item =
            CheckMenuItem::new("Run on Windows Startup", true, run_on_startup, None);
        let reload_item = MenuItem::new("Reload config.toml (Alt+Shift+R)", true, None);
        let exit_item = MenuItem::new("Exit LumeDesk", true, None);

        let sep1 = PredefinedMenuItem::separator();
        let sep2 = PredefinedMenuItem::separator();

        menu.append_items(&[
            &open_gui_item,
            &open_launcher_item,
            &sep1,
            &pause_wp_item,
            &startup_item,
            &reload_item,
            &sep2,
            &exit_item,
        ])
        .map_err(|err| AppError::Tray(format!("Failed to construct tray menu: {err}")))?;

        let open_gui_id = open_gui_item.id().clone();
        let open_launcher_id = open_launcher_item.id().clone();
        let reload_id = reload_item.id().clone();
        let exit_id = exit_item.id().clone();

        let events = Arc::new(Mutex::new(VecDeque::new()));
        let queue_cb = Arc::clone(&events);

        MenuEvent::set_event_handler(Some(Arc::new(move |ev: MenuEvent| {
            if let Ok(mut queue) = queue_cb.lock() {
                queue.push_back(ev);
            }
            if event_bridge_hwnd != 0 {
                // SAFETY: Wakes the daemon's blocking `GetMessageW` loop instantaneously.
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(event_bridge_hwnd as *mut c_void)),
                        WM_APP_MENU_EVENT,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        })));

        let icon = build_tray_icon()?;
        let tray_icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("LumeDesk — Right-click for Settings & Wallpaper Controls")
            .with_icon(icon)
            .build()
            .map_err(|err| AppError::Tray(format!("Failed to build tray icon: {err}")))?;

        Ok(Self {
            _tray_icon: tray_icon,
            events,
            open_gui_id,
            open_launcher_id,
            pause_wp_item,
            startup_item,
            reload_id,
            exit_id,
        })
    }

    pub fn drain_actions(&self) -> Vec<TrayAction> {
        let mut raw = Vec::new();
        if let Ok(mut queue) = self.events.lock() {
            while let Some(ev) = queue.pop_front() {
                raw.push(ev);
            }
        }

        let mut actions = Vec::with_capacity(raw.len());
        for ev in raw {
            if ev.id == self.open_gui_id {
                actions.push(TrayAction::OpenSettingsGui);
            } else if ev.id == self.open_launcher_id {
                actions.push(TrayAction::OpenLauncher);
            } else if ev.id == *self.pause_wp_item.id() {
                actions.push(TrayAction::ToggleWallpaperPause);
            } else if ev.id == *self.startup_item.id() {
                actions.push(TrayAction::ToggleRunOnStartup);
            } else if ev.id == self.reload_id {
                actions.push(TrayAction::ReloadConfig);
            } else if ev.id == self.exit_id {
                actions.push(TrayAction::Exit);
            }
        }
        actions
    }

    pub fn update_wallpaper_paused(&self, paused: bool) {
        self.pause_wp_item.set_text(if paused {
            "Resume Wallpaper"
        } else {
            "Pause Wallpaper"
        });
    }

    pub fn update_startup_checked(&self, enabled: bool) {
        self.startup_item.set_checked(enabled);
    }
}

impl Drop for TrayController {
    fn drop(&mut self) {
        MenuEvent::set_event_handler(None);
    }
}

/// Generates a crisp 32x32 cyan-to-violet play-badge tray icon procedurally.
fn build_tray_icon() -> Result<Icon> {
    const SIZE: u32 = 32;
    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];

    for y in 0..SIZE {
        for x in 0..SIZE {
            let fx = (x as f32 + 0.5) / SIZE as f32;
            let fy = (y as f32 + 0.5) / SIZE as f32;

            let half = 0.45_f32;
            let radius = 0.14_f32;
            let qx = (fx - 0.5).abs() - (half - radius);
            let qy = (fy - 0.5).abs() - (half - radius);
            let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
            let inside = qx.max(qy).min(0.0);
            let dist = outside + inside - radius;

            let alpha = (0.5 - dist * SIZE as f32).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }

            // Cyan (#0EA5E9) -> Violet (#8B5CF6) diagonal gradient.
            let t = ((fx + fy) * 0.5).clamp(0.0, 1.0);
            let mut r = 14.0 * (1.0 - t) + 139.0 * t;
            let mut g = 165.0 * (1.0 - t) + 92.0 * t;
            let mut b = 233.0 * (1.0 - t) + 246.0 * t;

            // Crisp anti-aliased white play emblem.
            let tri = play_triangle_coverage(fx, fy);
            if tri > 0.0 {
                r = r * (1.0 - tri) + 255.0 * tri;
                g = g * (1.0 - tri) + 255.0 * tri;
                b = b * (1.0 - tri) + 255.0 * tri;
            }

            let idx = ((y * SIZE + x) * 4) as usize;
            rgba[idx] = r.round() as u8;
            rgba[idx + 1] = g.round() as u8;
            rgba[idx + 2] = b.round() as u8;
            rgba[idx + 3] = (alpha * 255.0).round() as u8;
        }
    }

    Icon::from_rgba(rgba, SIZE, SIZE)
        .map_err(|err| AppError::Tray(format!("Failed to build RGBA tray icon: {err}")))
}

fn play_triangle_coverage(px: f32, py: f32) -> f32 {
    let (ax, ay) = (0.37_f32, 0.27_f32);
    let (bx, by) = (0.37_f32, 0.73_f32);
    let (cx, cy) = (0.74_f32, 0.50_f32);

    let edge = |x0: f32, y0: f32, x1: f32, y1: f32| -> f32 {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len = (dx * dx + dy * dy).sqrt();
        ((px - x0) * dy - (py - y0) * dx) / len
    };

    let min_d = edge(ax, ay, bx, by)
        .min(edge(bx, by, cx, cy))
        .min(edge(cx, cy, ax, ay));
    (0.5 + min_d * 32.0).clamp(0.0, 1.0)
}
