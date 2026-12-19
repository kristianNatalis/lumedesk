use std::collections::HashSet;
use std::ffi::c_void;
use std::panic;
use std::sync::{LazyLock, Mutex};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    InvalidateRect, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow,
};
use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::Shell::{ABM_REMOVE, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, IsWindow, SPI_GETDESKWALLPAPER, SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE,
    SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetParent, ShowWindow,
    SystemParametersInfoW,
};

use crate::error::debug_log;

#[derive(Default)]
struct SafetyRegistry {
    hidden_windows: HashSet<isize>,
    wallpaper_hwnd: Option<isize>,
    wallpaper_parent: Option<isize>,
    wallpaper_workerw: Option<isize>,
    appbar_hwnd: Option<isize>,
}

static SAFETY: LazyLock<Mutex<SafetyRegistry>> =
    LazyLock::new(|| Mutex::new(SafetyRegistry::default()));

/// Registers a window that was hidden by a Virtual Workspace so crash/exit recovery always restores it.
pub fn register_hidden_window(hwnd: HWND) {
    if !hwnd.0.is_null()
        && let Ok(mut reg) = SAFETY.lock()
    {
        reg.hidden_windows.insert(hwnd.0 as isize);
    }
}

/// Unregisters a window once it has been shown again or destroyed.
pub fn unregister_hidden_window(hwnd: HWND) {
    if !hwnd.0.is_null()
        && let Ok(mut reg) = SAFETY.lock()
    {
        reg.hidden_windows.remove(&(hwnd.0 as isize));
    }
}

/// Registers the active wallpaper host handles for emergency teardown and wallpaper refresh.
pub fn register_wallpaper_handles(
    wallpaper_hwnd: HWND,
    parent: HWND,
    background_workerw: Option<HWND>,
) {
    if let Ok(mut reg) = SAFETY.lock() {
        reg.wallpaper_hwnd = Some(wallpaper_hwnd.0 as isize);
        reg.wallpaper_parent = Some(parent.0 as isize);
        reg.wallpaper_workerw = background_workerw.map(|h| h.0 as isize);
    }
}

/// Clears wallpaper handles once `WallpaperWindow` has already completed normal cleanup.
pub fn clear_wallpaper_handles() {
    if let Ok(mut reg) = SAFETY.lock() {
        reg.wallpaper_hwnd = None;
        reg.wallpaper_parent = None;
        reg.wallpaper_workerw = None;
    }
}

/// Registers the Top Bar AppBar HWND so `ABM_REMOVE` is guaranteed on panic or shutdown.
pub fn register_appbar_hwnd(hwnd: HWND) {
    if !hwnd.0.is_null()
        && let Ok(mut reg) = SAFETY.lock()
    {
        reg.appbar_hwnd = Some(hwnd.0 as isize);
    }
}

/// Unregisters the Top Bar AppBar HWND after normal removal.
pub fn clear_appbar_hwnd() {
    if let Ok(mut reg) = SAFETY.lock() {
        reg.appbar_hwnd = None;
    }
}

/// Installs a global panic hook (runs even under `panic = "abort"`) that guarantees all hidden
/// workspace windows are revealed, AppBar space is released, and `WorkerW` wallpaper is refreshed.
pub fn install_panic_hook() {
    panic::set_hook(Box::new(|info| {
        debug_log(&format!("PANIC intercepted — restoring desktop state: {info}"));
        emergency_restore_desktop();
    }));
}

/// Restores all tracked desktop resources safely. Idempotent and safe to call on normal exit or crash.
pub fn emergency_restore_desktop() {
    let (hidden, wp_hwnd, wp_parent, wp_workerw, appbar_hwnd) = {
        match SAFETY.lock() {
            Ok(mut reg) => {
                let hidden: Vec<isize> = reg.hidden_windows.drain().collect();
                let wp_hwnd = reg.wallpaper_hwnd.take();
                let wp_parent = reg.wallpaper_parent.take();
                let wp_workerw = reg.wallpaper_workerw.take();
                let appbar = reg.appbar_hwnd.take();
                (hidden, wp_hwnd, wp_parent, wp_workerw, appbar)
            }
            Err(poisoned) => {
                let mut reg = poisoned.into_inner();
                let hidden: Vec<isize> = reg.hidden_windows.drain().collect();
                let wp_hwnd = reg.wallpaper_hwnd.take();
                let wp_parent = reg.wallpaper_parent.take();
                let wp_workerw = reg.wallpaper_workerw.take();
                let appbar = reg.appbar_hwnd.take();
                (hidden, wp_hwnd, wp_parent, wp_workerw, appbar)
            }
        }
    };

    // 1. Immediately restore every window hidden by Virtual Workspaces (`SW_SHOW`).
    for raw in hidden {
        let hwnd = HWND(raw as *mut c_void);
        // SAFETY: Validated via `IsWindow` before calling `ShowWindow`.
        unsafe {
            if IsWindow(Some(hwnd)).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }

    // 2. Release Top Bar reserved screen strip via `SHAppBarMessage(ABM_REMOVE)`.
    if let Some(raw) = appbar_hwnd {
        let hwnd = HWND(raw as *mut c_void);
        let mut abd = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            ..Default::default()
        };
        // SAFETY: Valid `APPBARDATA` structure for releasing AppBar registration.
        unsafe {
            let _ = SHAppBarMessage(ABM_REMOVE, &mut abd);
        }
    }

    // 3. Hide/detach wallpaper surface and refresh Windows' static wallpaper.
    if let Some(raw) = wp_hwnd {
        let hwnd = HWND(raw as *mut c_void);
        // SAFETY: Detaches and destroys our owned wallpaper window if still alive.
        unsafe {
            if IsWindow(Some(hwnd)).as_bool() {
                let _ = ShowWindow(hwnd, SW_HIDE);
                let _ = SetParent(hwnd, None);
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    if wp_parent.is_some() || wp_workerw.is_some() {
        refresh_shell_wallpaper(
            wp_parent.map(|r| HWND(r as *mut c_void)),
            wp_workerw.map(|r| HWND(r as *mut c_void)),
        );
    }
}

/// Invalidates desktop shell layers and signals Explorer to repaint the user's static wallpaper
/// without altering registry settings.
pub fn refresh_shell_wallpaper(parent: Option<HWND>, background_workerw: Option<HWND>) {
    // SAFETY: Standard Win32 shell invalidation + non-destructive `SPI_SETDESKWALLPAPER` redraw.
    unsafe {
        if let Some(p) = parent
            && !p.0.is_null()
        {
            let _ = InvalidateRect(Some(p), None, true);
            let _ = RedrawWindow(
                Some(p),
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
            );
        }
        if let Some(w) = background_workerw
            && !w.0.is_null()
        {
            let _ = InvalidateRect(Some(w), None, true);
            let _ = RedrawWindow(
                Some(w),
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
            );
        }

        let mut path_buf = [0u16; 1024];
        let ok = SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            path_buf.len() as u32,
            Some(path_buf.as_mut_ptr() as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        if ok.is_ok() {
            let _ = SystemParametersInfoW(
                SPI_SETDESKWALLPAPER,
                0,
                Some(path_buf.as_ptr() as *mut c_void),
                SPIF_SENDCHANGE,
            );
        }
    }
}

/// Hints Windows to trim idle resident memory pages of the daemon process so RAM stays minimal.
pub fn trim_process_working_set() {
    // SAFETY: `K32EmptyWorkingSet` on the current process handle is safe and non-destructive.
    unsafe {
        let _ = K32EmptyWorkingSet(GetCurrentProcess());
    }
}
