#![windows_subsystem = "windows"]

mod config;
mod error;
mod gui;
mod hotkey;
mod launcher;
mod monitor;
mod safety;
mod template;
mod tray;
mod wallpaper;

use std::env;
use std::process::Command;

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, KillTimer, MSG, PostQuitMessage, SetTimer, TranslateMessage,
    WM_HOTKEY, WM_TIMER,
};
use windows::core::{PCWSTR, w};

use crate::config::AppConfig;
use crate::error::{Result, debug_log, init_log, show_error_dialog};
use crate::hotkey::{HotkeyAction, HotkeyManager};
use crate::launcher::QuickLauncher;
use crate::monitor::OcclusionMonitor;
use crate::tray::{TrayAction, TrayController};
use crate::wallpaper::{
    EventBridgeWindow, WM_APP_DISPLAY_CHANGED, WM_APP_ENSURE_WALLPAPER_ZORDER,
    WM_APP_EXPLORER_RESTARTED, WM_APP_MENU_EVENT, WM_APP_OPEN_GUI, WM_APP_RELOAD_CONFIG,
    WM_APP_TOGGLE_WP_PAUSE, WallpaperEngine, WallpaperWindow,
};

const BOOT_STABILIZE_TIMER_FAST: usize = 0x701;
const BOOT_STABILIZE_TIMER_MID: usize = 0x702;
const BOOT_STABILIZE_TIMER_LATE: usize = 0x703;

struct NamedMutexGuard(HANDLE);

impl NamedMutexGuard {
    fn acquire(name: PCWSTR) -> Option<Self> {
        // SAFETY: Creates a per-session named Win32 mutex for single-instance enforcement.
        unsafe {
            let handle = CreateMutexW(None, false, name).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return None;
            }
            Some(Self(handle))
        }
    }
}

impl Drop for NamedMutexGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes owned mutex handle.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct StaComGuard(bool);

impl StaComGuard {
    fn init() -> Self {
        // SAFETY: Initializes single-threaded COM apartment on the daemon UI thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self(hr.is_ok())
    }
}

impl Drop for StaComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Paired with `CoInitializeEx` on this thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn spawn_gui_process() {
    if let Ok(exe) = env::current_exe() {
        let _ = Command::new(exe).arg("--gui").spawn();
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let is_gui_mode = args.iter().any(|arg| arg == "--gui");
    let is_autostart = args.iter().any(|arg| arg == "--autostart");

    if is_gui_mode {
        let Some(_gui_guard) = NamedMutexGuard::acquire(w!("Local\\LumeDeskGuiMutex")) else {
            let _ = gui::focus_existing_gui_window();
            return;
        };

        init_log("gui");
        wallpaper::enable_dpi_awareness();
        if let Err(err) = gui::run_settings_gui() {
            debug_log(&format!("GUI launch error: {err}"));
            show_error_dialog(&format!("LumeDesk Settings could not start:\n\n{err}"));
        }
        return;
    }

    let Some(_daemon_guard) = NamedMutexGuard::acquire(w!("Local\\LumeDeskDaemonMutex")) else {
        // Re-launching `lumedesk.exe` interactively while daemon is already active opens Settings!
        if !is_autostart && !gui::focus_existing_gui_window() {
            spawn_gui_process();
        }
        return;
    };

    safety::install_panic_hook();
    init_log("daemon");
    wallpaper::enable_dpi_awareness();
    let _com_sta = StaComGuard::init();

    if let Err(err) = run_daemon(is_autostart) {
        debug_log(&format!("Fatal LumeDesk daemon error: {err}"));
        safety::emergency_restore_desktop();
        if !is_autostart {
            show_error_dialog(&format!(
                "LumeDesk daemon could not start:\n\n{err}\n\nCheck %USERPROFILE%\\.config\\lumedesk\\lumedesk.log for details."
            ));
        }
    }
}

fn run_daemon(is_autostart: bool) -> Result<()> {
    let mut cfg = AppConfig::load_or_create();

    // Keep Windows Startup registry synchronized with `cfg.system.run_on_startup` (default `true`).
    if let Err(err) = config::set_run_on_startup(cfg.system.run_on_startup) {
        debug_log(&format!("Failed to sync Windows Startup registry: {err}"));
    }

    let first_run_without_video = !is_autostart && cfg.wallpaper.video_path.is_none();

    let event_bridge = EventBridgeWindow::create()?;
    let show_wp = cfg.wallpaper.enabled
        && cfg
            .wallpaper
            .video_path
            .as_ref()
            .is_some_and(|p| p.is_file());
    let mut wp_window =
        WallpaperWindow::create(cfg.wallpaper.span_all_monitors, show_wp, is_autostart)?;
    let initial_bounds = wp_window.bounds();

    let mut wp_engine = WallpaperEngine::spawn(
        wp_window.hwnd_raw(),
        initial_bounds.width.max(1) as u32,
        initial_bounds.height.max(1) as u32,
        &cfg.wallpaper,
    )?;

    let mut quick_launcher = QuickLauncher::create(&cfg.theme)?;

    let ignored_hwnds = vec![
        event_bridge.hwnd_raw(),
        wp_window.hwnd_raw(),
        quick_launcher.hwnd_raw(),
    ];

    let mut occlusion_monitor = OcclusionMonitor::spawn(
        wp_engine.auto_pause_handle(),
        event_bridge.hwnd_raw(),
        ignored_hwnds,
        wp_window.screen_rect(),
        cfg.wallpaper.span_all_monitors,
        cfg.wallpaper.auto_pause,
    )?;

    let mut hotkeys = HotkeyManager::register_all(event_bridge.hwnd(), &cfg.keybindings);
    let tray = TrayController::new(config::is_run_on_startup_enabled(), event_bridge.hwnd_raw())?;

    // One-shot post-startup stabilization timers (+3s, +8s, +20s) perform swapchain-safe
    // Z-order verification so late Windows boot theme/Spotlight refreshes never bury us.
    // SAFETY: One-shot timers attached to our owned `event_bridge` HWND and killed immediately.
    unsafe {
        let _ = SetTimer(
            Some(event_bridge.hwnd()),
            BOOT_STABILIZE_TIMER_FAST,
            3_000,
            None,
        );
        let _ = SetTimer(
            Some(event_bridge.hwnd()),
            BOOT_STABILIZE_TIMER_MID,
            8_000,
            None,
        );
        let _ = SetTimer(
            Some(event_bridge.hwnd()),
            BOOT_STABILIZE_TIMER_LATE,
            20_000,
            None,
        );
    }

    safety::trim_process_working_set();

    if first_run_without_video {
        spawn_gui_process();
    }

    let mut msg = MSG::default();
    loop {
        // SAFETY: Standard Win32 blocking message retrieval (0% idle CPU).
        let status = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if status.0 <= 0 {
            break;
        }

        if msg.message == WM_HOTKEY && msg.hwnd == event_bridge.hwnd() {
            if let Some(action) = hotkeys.resolve(msg.wParam.0 as i32) {
                match action {
                    HotkeyAction::ToggleLauncher => quick_launcher.toggle(),
                    HotkeyAction::ToggleWallpaperPause => {
                        let paused = wp_engine.toggle_user_pause();
                        tray.update_wallpaper_paused(paused);
                    }
                    HotkeyAction::ReloadConfig => {
                        reload_all_config(
                            &mut cfg,
                            &mut wp_window,
                            &mut wp_engine,
                            &quick_launcher,
                            &occlusion_monitor,
                            &mut hotkeys,
                            &tray,
                        );
                    }
                }
            }
            continue;
        }

        if msg.hwnd == event_bridge.hwnd() {
            match msg.message {
                WM_TIMER
                    if msg.wParam.0 == BOOT_STABILIZE_TIMER_FAST
                        || msg.wParam.0 == BOOT_STABILIZE_TIMER_MID
                        || msg.wParam.0 == BOOT_STABILIZE_TIMER_LATE =>
                {
                    // SAFETY: Cancels one-shot stabilization timer.
                    unsafe {
                        let _ = KillTimer(Some(event_bridge.hwnd()), msg.wParam.0);
                    }
                    let should_show = wp_engine.apply_config(&cfg.wallpaper);
                    wp_window.set_visible(should_show);
                    if should_show && wp_window.ensure_z_order() {
                        wp_engine.reset_pipeline();
                    }
                    continue;
                }
                WM_APP_ENSURE_WALLPAPER_ZORDER => {
                    if wp_window.ensure_z_order() {
                        wp_engine.reset_pipeline();
                    }
                    continue;
                }
                WM_APP_MENU_EVENT => {
                    for action in tray.drain_actions() {
                        match action {
                            TrayAction::OpenSettingsGui => {
                                if !gui::focus_existing_gui_window() {
                                    spawn_gui_process();
                                }
                            }
                            TrayAction::OpenLauncher => {
                                quick_launcher.toggle();
                            }
                            TrayAction::ToggleWallpaperPause => {
                                let paused = wp_engine.toggle_user_pause();
                                tray.update_wallpaper_paused(paused);
                            }
                            TrayAction::ToggleRunOnStartup => {
                                let next = !config::is_run_on_startup_enabled();
                                cfg.system.run_on_startup = next;
                                let _ = config::set_run_on_startup(next);
                                let _ = cfg.save();
                                tray.update_startup_checked(config::is_run_on_startup_enabled());
                            }
                            TrayAction::ReloadConfig => {
                                reload_all_config(
                                    &mut cfg,
                                    &mut wp_window,
                                    &mut wp_engine,
                                    &quick_launcher,
                                    &occlusion_monitor,
                                    &mut hotkeys,
                                    &tray,
                                );
                            }
                            TrayAction::Exit => {
                                // SAFETY: Breaks the Win32 `GetMessageW` loop cleanly.
                                unsafe {
                                    PostQuitMessage(0);
                                }
                            }
                        }
                    }
                    continue;
                }
                WM_APP_RELOAD_CONFIG => {
                    reload_all_config(
                        &mut cfg,
                        &mut wp_window,
                        &mut wp_engine,
                        &quick_launcher,
                        &occlusion_monitor,
                        &mut hotkeys,
                        &tray,
                    );
                    continue;
                }
                WM_APP_TOGGLE_WP_PAUSE => {
                    let paused = wp_engine.toggle_user_pause();
                    tray.update_wallpaper_paused(paused);
                    continue;
                }
                WM_APP_OPEN_GUI => {
                    if !gui::focus_existing_gui_window() {
                        spawn_gui_process();
                    }
                    continue;
                }
                WM_APP_DISPLAY_CHANGED => {
                    if let Ok(new_bounds) = wp_window.update_layout(cfg.wallpaper.span_all_monitors)
                    {
                        wp_engine.resize(
                            new_bounds.width.max(1) as u32,
                            new_bounds.height.max(1) as u32,
                        );
                        occlusion_monitor.update_target(
                            wp_window.screen_rect(),
                            cfg.wallpaper.span_all_monitors,
                        );
                    }
                    continue;
                }
                WM_APP_EXPLORER_RESTARTED => {
                    debug_log("Explorer restarted; re-attaching wallpaper.");
                    if let Ok(new_bounds) = wp_window.reattach() {
                        wp_engine.resize(
                            new_bounds.width.max(1) as u32,
                            new_bounds.height.max(1) as u32,
                        );
                        wp_engine.reset_pipeline();
                        occlusion_monitor.update_target(
                            wp_window.screen_rect(),
                            cfg.wallpaper.span_all_monitors,
                        );
                    }
                    continue;
                }
                _ => {}
            }
        }

        // SAFETY: Standard Win32 message dispatch for Quick Launcher and Tray windows.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    drop(tray);
    drop(hotkeys);
    drop(quick_launcher);
    occlusion_monitor.shutdown();
    wp_engine.shutdown();
    wp_window.restore_and_destroy();
    safety::emergency_restore_desktop();
    drop(event_bridge);

    debug_log("LumeDesk daemon exited cleanly.");
    Ok(())
}

fn reload_all_config(
    cfg: &mut AppConfig,
    wp_window: &mut WallpaperWindow,
    wp_engine: &mut WallpaperEngine,
    quick_launcher: &QuickLauncher,
    occlusion_monitor: &OcclusionMonitor,
    hotkeys: &mut HotkeyManager,
    tray: &TrayController,
) {
    let next = AppConfig::load_or_create();
    debug_log("Reloading config.toml across all modules.");

    if next.system.run_on_startup != cfg.system.run_on_startup {
        let _ = config::set_run_on_startup(next.system.run_on_startup);
    }

    if next.wallpaper.span_all_monitors != cfg.wallpaper.span_all_monitors
        && let Ok(new_bounds) = wp_window.update_layout(next.wallpaper.span_all_monitors)
    {
        wp_engine.resize(
            new_bounds.width.max(1) as u32,
            new_bounds.height.max(1) as u32,
        );
        occlusion_monitor.update_target(wp_window.screen_rect(), next.wallpaper.span_all_monitors);
    }

    let show_wp = wp_engine.apply_config(&next.wallpaper);
    wp_window.set_visible(show_wp);
    if show_wp && wp_window.ensure_z_order() {
        wp_engine.reset_pipeline();
    }
    occlusion_monitor.set_auto_pause_enabled(next.wallpaper.auto_pause);

    quick_launcher.apply_theme(&next.theme);
    hotkeys.reload(&next.keybindings);
    tray.update_startup_checked(config::is_run_on_startup_enabled());

    *cfg = next;
    safety::trim_process_working_set();
}
