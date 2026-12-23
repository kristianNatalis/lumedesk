use std::ffi::c_void;
use std::panic;
use std::sync::{LazyLock, Mutex};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    InvalidateRect, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow,
};
use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, IsWindow, SPI_GETDESKWALLPAPER, SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE,
    SW_HIDE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetParent, ShowWindow, SystemParametersInfoW,
};

use crate::error::debug_log;

#[derive(Default)]
struct SafetyRegistry {
    wallpaper_hwnd: Option<isize>,
    wallpaper_parent: Option<isize>,
    wallpaper_workerw: Option<isize>,
}

static SAFETY: LazyLock<Mutex<SafetyRegistry>> =
    LazyLock::new(|| Mutex::new(SafetyRegistry::default()));

/// Registers the active wallpaper host handles for emergency teardown and static wallpaper refresh.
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

/// Clears wallpaper handles once `WallpaperWindow` has completed normal cleanup.
pub fn clear_wallpaper_handles() {
    if let Ok(mut reg) = SAFETY.lock() {
        reg.wallpaper_hwnd = None;
        reg.wallpaper_parent = None;
        reg.wallpaper_workerw = None;
    }
}

/// Installs a global panic hook (runs even under `panic = "abort"`) ensuring `WorkerW`
/// is always detached and Windows' static wallpaper is cleanly restored on unexpected exit.
pub fn install_panic_hook() {
    panic::set_hook(Box::new(|info| {
        debug_log(&format!("PANIC intercepted — restoring desktop wallpaper: {info}"));
        emergency_restore_desktop();
    }));
}

/// Detaches the wallpaper surface and refreshes Windows' static wallpaper safely.
pub fn emergency_restore_desktop() {
    let (wp_hwnd, wp_parent, wp_workerw) = {
        match SAFETY.lock() {
            Ok(mut reg) => (
                reg.wallpaper_hwnd.take(),
                reg.wallpaper_parent.take(),
                reg.wallpaper_workerw.take(),
            ),
            Err(poisoned) => {
                let mut reg = poisoned.into_inner();
                (
                    reg.wallpaper_hwnd.take(),
                    reg.wallpaper_parent.take(),
                    reg.wallpaper_workerw.take(),
                )
            }
        }
    };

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
