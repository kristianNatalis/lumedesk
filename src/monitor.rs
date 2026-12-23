use std::ffi::c_void;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromRect,
};
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_NOT_PRESENT, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
    SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect,
    IsIconic, IsWindowVisible, IsZoomed, PostMessageW, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

use crate::error::{AppError, Result, debug_log};
use crate::wallpaper::{WM_APP_ENSURE_WALLPAPER_ZORDER, WallpaperAutoPauseHandle};

const POLL_INTERVAL: Duration = Duration::from_millis(750);
const FULLSCREEN_COVERAGE_THRESHOLD: f64 = 0.92;
const MAXIMIZED_COVERAGE_THRESHOLD: f64 = 0.85;

struct MonitorConfigState {
    auto_pause_enabled: bool,
    target_rect: RECT,
    span_all_monitors: bool,
    ignored_hwnds: Vec<isize>,
    shutdown: bool,
}

/// Polls every 750ms to detect fullscreen games, locked workstations, or maximized desktop
/// coverage so the video wallpaper drops to 0% CPU/GPU whenever the desktop is occluded.
pub struct OcclusionMonitor {
    shared: Arc<(Mutex<MonitorConfigState>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl OcclusionMonitor {
    pub fn spawn(
        player: WallpaperAutoPauseHandle,
        event_bridge_hwnd: isize,
        ignored_hwnds: Vec<isize>,
        target_rect: RECT,
        span_all_monitors: bool,
        auto_pause_enabled: bool,
    ) -> Result<Self> {
        let shared = Arc::new((
            Mutex::new(MonitorConfigState {
                auto_pause_enabled,
                target_rect,
                span_all_monitors,
                ignored_hwnds,
                shutdown: false,
            }),
            Condvar::new(),
        ));

        let worker_shared = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("lumedesk-monitor".into())
            .spawn(move || {
                run_monitor_loop(worker_shared, player, event_bridge_hwnd);
            })
            .map_err(|err| AppError::Desktop(format!("Failed to spawn monitor thread: {err}")))?;

        Ok(Self {
            shared,
            thread: Some(handle),
        })
    }

    pub fn set_auto_pause_enabled(&self, enabled: bool) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.auto_pause_enabled = enabled;
            cvar.notify_all();
        }
    }

    pub fn update_target(&self, target_rect: RECT, span_all_monitors: bool) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.target_rect = target_rect;
            state.span_all_monitors = span_all_monitors;
            cvar.notify_all();
        }
    }

    pub fn shutdown(&mut self) {
        {
            let (lock, cvar) = &*self.shared;
            if let Ok(mut state) = lock.lock() {
                state.shutdown = true;
                cvar.notify_all();
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for OcclusionMonitor {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_monitor_loop(
    shared: Arc<(Mutex<MonitorConfigState>, Condvar)>,
    player: WallpaperAutoPauseHandle,
    event_bridge_hwnd: isize,
) {
    let (lock, cvar) = &*shared;
    let mut last_paused: Option<bool> = None;

    loop {
        let (auto_pause, target_rect, span_all, ignored, shutdown) = {
            let mut guard = match lock.lock() {
                Ok(g) => g,
                Err(_) => break,
            };

            // Sleep with 0% CPU when auto-pause is turned off.
            if !guard.auto_pause_enabled && !guard.shutdown {
                if last_paused != Some(false) {
                    player.set_auto_paused(false);
                    last_paused = Some(false);
                }
                guard = match cvar.wait(guard) {
                    Ok(g) => g,
                    Err(_) => break,
                };
            }

            (
                guard.auto_pause_enabled,
                guard.target_rect,
                guard.span_all_monitors,
                guard.ignored_hwnds.clone(),
                guard.shutdown,
            )
        };

        if shutdown {
            break;
        }

        if auto_pause {
            let (is_fullscreen_app, is_occluded) =
                evaluate_desktop_state(&ignored, target_rect, span_all);
            let desired_pause = is_fullscreen_app || is_occluded;
            if last_paused != Some(desired_pause) {
                player.set_auto_paused(desired_pause);
                last_paused = Some(desired_pause);
                debug_log(if desired_pause {
                    "Auto-pause engaged (fullscreen/maximized window or locked session)"
                } else {
                    "Auto-pause released (desktop visible)"
                });
                // Whenever desktop becomes visible (after unlock, boot, or minimizing apps),
                // non-invasively verify wallpaper Z-order so Explorer never buries us.
                if !desired_pause && event_bridge_hwnd != 0 {
                    // SAFETY: Async message posted to the daemon's event bridge HWND.
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(event_bridge_hwnd as *mut c_void)),
                            WM_APP_ENSURE_WALLPAPER_ZORDER,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }
        }

        if let Ok(guard) = lock.lock() {
            if guard.shutdown {
                break;
            }
            let _ = cvar.wait_timeout(guard, POLL_INTERVAL);
        }
    }
}

/// Returns `(is_exclusive_or_borderless_fullscreen, is_desktop_occluded)`.
fn evaluate_desktop_state(
    ignored_hwnds: &[isize],
    target_rect: RECT,
    span_all_monitors: bool,
) -> (bool, bool) {
    // 1. Shell Notification State (exclusive D3D games, presentation mode, lock screen).
    // SAFETY: `SHQueryUserNotificationState` has no pointer preconditions.
    if let Ok(state) = unsafe { SHQueryUserNotificationState() }
        && (state == QUNS_BUSY
            || state == QUNS_RUNNING_D3D_FULL_SCREEN
            || state == QUNS_PRESENTATION_MODE
            || state == QUNS_NOT_PRESENT)
    {
        let exclusive = state == QUNS_RUNNING_D3D_FULL_SCREEN
            || state == QUNS_BUSY
            || state == QUNS_PRESENTATION_MODE;
        return (exclusive, true);
    }

    // 2. Check whether the foreground window is a true borderless fullscreen app/game covering full rcMonitor.
    let fg = unsafe { GetForegroundWindow() };
    let fg_is_fullscreen = is_borderless_fullscreen_window(fg, ignored_hwnds, target_rect);
    if fg_is_fullscreen {
        return (true, true);
    }

    // 3. Check general maximized / covering window occlusion across watched monitor work areas.
    let watched_areas = collect_watched_work_areas(target_rect, span_all_monitors);
    if watched_areas.is_empty() {
        return (false, false);
    }

    if watched_areas.len() == 1 && is_occluding_window(fg, ignored_hwnds, watched_areas[0]) {
        return (false, true);
    }

    let mut probe = OcclusionProbe {
        ignored_hwnds,
        areas: watched_areas,
        covered: Vec::new(),
    };
    probe.covered.resize(probe.areas.len(), false);

    // SAFETY: `probe` stays alive on stack throughout synchronous `EnumWindows`.
    unsafe {
        let _ = EnumWindows(
            Some(enum_occlusion_proc),
            LPARAM(&mut probe as *mut OcclusionProbe as isize),
        );
    }

    let occluded = probe.covered.iter().all(|&c| c);
    (false, occluded)
}

fn is_borderless_fullscreen_window(hwnd: HWND, ignored: &[isize], target_rect: RECT) -> bool {
    if !is_candidate_window(hwnd, ignored) {
        return false;
    }
    let Some((win_rect, zoomed)) = visible_window_rect(hwnd) else {
        return false;
    };
    if zoomed {
        return false;
    }

    // Compare against the full physical monitor rectangle (including taskbar area).
    // SAFETY: Query monitor bounds containing `target_rect`.
    let monitor = unsafe { MonitorFromRect(&target_rect, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { !GetMonitorInfoW(monitor, &mut info).as_bool() } {
        return false;
    }

    let mon = info.rcMonitor;
    win_rect.left <= mon.left + 2
        && win_rect.top <= mon.top + 2
        && win_rect.right >= mon.right - 2
        && win_rect.bottom >= mon.bottom - 2
}

struct MonitorCollectState {
    target_rect: RECT,
    work_areas: Vec<RECT>,
}

unsafe extern "system" fn enum_monitors_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _clip: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    if lparam.0 == 0 {
        return BOOL(0);
    }
    // SAFETY: `lparam` points to stack-allocated `MonitorCollectState`.
    let state = unsafe { &mut *(lparam.0 as *mut MonitorCollectState) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: Valid `HMONITOR` supplied by `EnumDisplayMonitors`.
    if unsafe { GetMonitorInfoW(hmonitor, &mut info).as_bool() }
        && intersection_area(info.rcMonitor, state.target_rect) > 0
    {
        state.work_areas.push(info.rcWork);
    }
    BOOL(1)
}

fn collect_watched_work_areas(target_rect: RECT, span_all_monitors: bool) -> Vec<RECT> {
    if !span_all_monitors {
        // SAFETY: Queries monitor work area for the target monitor.
        let monitor = unsafe { MonitorFromRect(&target_rect, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
            return vec![info.rcWork];
        }
        return vec![target_rect];
    }

    let mut state = MonitorCollectState {
        target_rect,
        work_areas: Vec::with_capacity(4),
    };
    // SAFETY: `state` remains alive throughout synchronous `EnumDisplayMonitors`.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitors_proc),
            LPARAM(&mut state as *mut MonitorCollectState as isize),
        );
    }

    if state.work_areas.is_empty() {
        vec![target_rect]
    } else {
        state.work_areas
    }
}

struct OcclusionProbe<'a> {
    ignored_hwnds: &'a [isize],
    areas: Vec<RECT>,
    covered: Vec<bool>,
}

unsafe extern "system" fn enum_occlusion_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if lparam.0 == 0 {
        return BOOL(0);
    }
    // SAFETY: `lparam` points to stack-allocated `OcclusionProbe`.
    let probe = unsafe { &mut *(lparam.0 as *mut OcclusionProbe<'_>) };

    if !is_candidate_window(hwnd, probe.ignored_hwnds) {
        return BOOL(1);
    }

    let Some((win_rect, zoomed)) = visible_window_rect(hwnd) else {
        return BOOL(1);
    };

    for (idx, &area) in probe.areas.iter().enumerate() {
        if !probe.covered[idx] && rect_occludes_area(win_rect, area, zoomed) {
            probe.covered[idx] = true;
        }
    }

    if probe.covered.iter().all(|&c| c) {
        BOOL(0)
    } else {
        BOOL(1)
    }
}

fn is_occluding_window(hwnd: HWND, ignored: &[isize], area: RECT) -> bool {
    if !is_candidate_window(hwnd, ignored) {
        return false;
    }
    let Some((win_rect, zoomed)) = visible_window_rect(hwnd) else {
        return false;
    };
    rect_occludes_area(win_rect, area, zoomed)
}

fn is_candidate_window(hwnd: HWND, ignored: &[isize]) -> bool {
    if hwnd.0.is_null() || ignored.contains(&(hwnd.0 as isize)) {
        return false;
    }

    // SAFETY: Read-only Win32 window state queries.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return false;
        }

        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return false;
        }

        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return false;
        }

        let mut class_buf = [0u16; 64];
        let len = GetClassNameW(hwnd, &mut class_buf) as usize;
        if len > 0 {
            let class_name = String::from_utf16_lossy(&class_buf[..len]);
            if matches!(
                class_name.as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "DV2ControlHost"
                    | "NotifyIconOverflowWindow"
                    | "TopLevelWindowForOverflowXamlIsland"
                    | "LumeDeskTopBarClass"
                    | "LumeDeskLauncherClass"
                    | "LumeDeskWallpaperSurfaceClass"
                    | "LumeDeskEventBridgeClass"
            ) {
                return false;
            }
        }
    }

    true
}

fn visible_window_rect(hwnd: HWND) -> Option<(RECT, bool)> {
    let mut rect = RECT::default();
    // SAFETY: Queries visible DWM extended frame bounds with `GetWindowRect` fallback.
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
        .is_ok()
            || GetWindowRect(hwnd, &mut rect).is_ok()
    };

    if !ok || rect.right <= rect.left || rect.bottom <= rect.top {
        return None;
    }

    // SAFETY: Standard Win32 maximized state check.
    let zoomed = unsafe { IsZoomed(hwnd).as_bool() };
    Some((rect, zoomed))
}

pub(crate) fn rect_occludes_area(win_rect: RECT, area: RECT, zoomed: bool) -> bool {
    let area_pixels = rect_area(area);
    if area_pixels <= 0 {
        return false;
    }
    let overlap = intersection_area(win_rect, area);
    if overlap <= 0 {
        return false;
    }
    let coverage = overlap as f64 / area_pixels as f64;
    let threshold = if zoomed {
        MAXIMIZED_COVERAGE_THRESHOLD
    } else {
        FULLSCREEN_COVERAGE_THRESHOLD
    };
    coverage >= threshold
}

fn rect_area(r: RECT) -> i64 {
    (r.right - r.left).max(0) as i64 * (r.bottom - r.top).max(0) as i64
}

pub(crate) fn intersection_area(a: RECT, b: RECT) -> i64 {
    let left = a.left.max(b.left);
    let top = a.top.max(b.top);
    let right = a.right.min(b.right);
    let bottom = a.bottom.min(b.bottom);
    if right <= left || bottom <= top {
        0
    } else {
        (right - left) as i64 * (bottom - top) as i64
    }
}

#[cfg(test)]
mod tests {
    use super::{intersection_area, rect_occludes_area};
    use windows::Win32::Foundation::RECT;

    #[test]
    fn maximized_window_covers_work_area() {
        let area = RECT {
            left: 0,
            top: 32,
            right: 1920,
            bottom: 1032,
        };
        assert!(rect_occludes_area(area, area, true));
    }

    #[test]
    fn non_overlapping_rects_have_zero_intersection() {
        let a = RECT {
            left: 0,
            top: 0,
            right: 500,
            bottom: 500,
        };
        let b = RECT {
            left: 600,
            top: 0,
            right: 1200,
            bottom: 500,
        };
        assert_eq!(intersection_area(a, b), 0);
    }
}
