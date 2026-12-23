use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    COLORREF, GetLastError, HWND, LPARAM, LRESULT, NO_ERROR, POINT, RECT, SetLastError, WPARAM,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL,
    D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT,
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_DISCARD,
    DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIDevice3,
    IDXGIFactory2, IDXGISwapChain1,
};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, GetMonitorInfoW, GetStockObject, HBRUSH, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MapWindowPoints, MonitorFromPoint, UpdateWindow,
};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFAttributes, IMFDXGIDeviceManager, IMFMediaEngine,
    IMFMediaEngineClassFactory, IMFMediaEngineEx, IMFMediaEngineNotify, IMFMediaEngineNotify_Impl,
    MF_ACCESSMODE_READ, MF_FILEFLAGS_NONE, MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_DXGI_MANAGER,
    MF_MEDIA_ENGINE_EVENT, MF_MEDIA_ENGINE_EVENT_CANPLAY, MF_MEDIA_ENGINE_EVENT_ENDED,
    MF_MEDIA_ENGINE_EVENT_ERROR, MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA,
    MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, MF_OPENMODE_FAIL_IF_NOT_EXIST, MF_VERSION, MFARGB,
    MFCreateAttributes, MFCreateDXGIDeviceManager, MFCreateFile, MFSTARTUP_LITE, MFShutdown,
    MFStartup, MFVideoNormalizedRect,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, DPI_AWARENESS_CONTEXT_SYSTEM_AWARE,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_OWNDC, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, EnumWindows,
    FindWindowExW, FindWindowW, GA_PARENT, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetSystemMetrics,
    GetWindowLongW, HWND_BOTTOM, HWND_TOP, IsWindow, IsWindowVisible, LWA_ALPHA, PostMessageW,
    PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SM_CXSCREEN, SM_CXVIRTUALSCREEN,
    SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SMTO_NORMAL,
    SPI_SETDESKWALLPAPER, SW_HIDE, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageTimeoutW,
    SetLayeredWindowAttributes, SetParent, SetWindowLongW, SetWindowPos, ShowWindow, WM_APP,
    WM_CLOSE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_ERASEBKGND, WM_SETTINGCHANGE,
    WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};
use windows::core::{BOOL, BSTR, IUnknown, Interface, PCWSTR, implement, w};

use crate::config::WallpaperConfig;
use crate::error::{AppError, Result, debug_log};
use crate::safety;

const WALLPAPER_CLASS_NAME: PCWSTR = w!("LumeDeskWallpaperSurfaceClass");
pub const EVENT_BRIDGE_CLASS_NAME: PCWSTR = w!("LumeDeskEventBridgeClass");
const WM_SPAWN_WORKERW: u32 = 0x052C;

/// Custom Win32 IPC messages scoped strictly to `EventBridgeWindow`.
pub const WM_APP_DISPLAY_CHANGED: u32 = WM_APP + 0x201;
pub const WM_APP_EXPLORER_RESTARTED: u32 = WM_APP + 0x202;
pub const WM_APP_MENU_EVENT: u32 = WM_APP + 0x203;
pub const WM_APP_RELOAD_CONFIG: u32 = WM_APP + 0x204;
pub const WM_APP_TOGGLE_WP_PAUSE: u32 = WM_APP + 0x205;
pub const WM_APP_OPEN_GUI: u32 = WM_APP + 0x206;
pub const WM_APP_ENSURE_WALLPAPER_ZORDER: u32 = WM_APP + 0x20B;

static CLASSES_REGISTERED: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

/// Physical pixel bounds of a target display area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopBounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Detected Windows shell composition architecture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopMode {
    /// Windows 10 & Windows 11 (<= 23H2): sibling top-level `WorkerW` behind `SHELLDLL_DefView`.
    ClassicWorkerW,
    /// Windows 11 24H2+/26H2 Raised Desktop: layered child directly under `Progman`.
    RaisedProgman,
}

/// Shell window handles required to position a live wallpaper behind desktop icons.
#[derive(Debug, Clone, Copy)]
pub struct DesktopHost {
    pub parent: HWND,
    pub shell_def_view: Option<HWND>,
    pub background_workerw: Option<HWND>,
    pub mode: DesktopMode,
}

/// Lock-free wallpaper playback state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum WallpaperStatus {
    Disabled = 0,
    Idle = 1,
    Playing = 2,
    Paused = 3,
    AutoPaused = 4,
}

/// Enables Per-Monitor V2 DPI awareness before any Win32 window is created.
pub fn enable_dpi_awareness() {
    // SAFETY: Standard process-wide DPI initialization called once at startup.
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_err() {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        }
    }
}

/// Returns native physical pixel bounds of the primary monitor.
pub fn primary_monitor_bounds() -> DesktopBounds {
    // SAFETY: Standard Win32 monitor query.
    unsafe {
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            let r = info.rcMonitor;
            if r.right > r.left && r.bottom > r.top {
                return DesktopBounds {
                    x: r.left,
                    y: r.top,
                    width: r.right - r.left,
                    height: r.bottom - r.top,
                };
            }
        }
        DesktopBounds {
            x: 0,
            y: 0,
            width: GetSystemMetrics(SM_CXSCREEN).max(1),
            height: GetSystemMetrics(SM_CYSCREEN).max(1),
        }
    }
}

/// Returns full virtual desktop bounds spanning all monitors.
pub fn virtual_desktop_bounds() -> DesktopBounds {
    // SAFETY: `GetSystemMetrics` has no pointer preconditions.
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if width > 0 && height > 0 {
            DesktopBounds {
                x,
                y,
                width,
                height,
            }
        } else {
            primary_monitor_bounds()
        }
    }
}

pub fn target_bounds(span_all_monitors: bool) -> DesktopBounds {
    if span_all_monitors {
        virtual_desktop_bounds()
    } else {
        primary_monitor_bounds()
    }
}

/// Sends an IPC message to an already-running LumeDesk daemon process (used by `--gui` live-reload).
pub fn notify_daemon(message: u32) -> bool {
    // SAFETY: Searches for the daemon's hidden event bridge window and posts an async message.
    unsafe {
        if let Ok(hwnd) = FindWindowW(EVENT_BRIDGE_CLASS_NAME, PCWSTR::null())
            && !hwnd.0.is_null()
        {
            let _ = PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0));
            return true;
        }
    }
    false
}

struct EnumShellState {
    shell_def_view: Option<HWND>,
    sibling_workerw: Option<HWND>,
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if lparam.0 == 0 {
        return BOOL(0);
    }
    // SAFETY: `lparam` points to stack-allocated `EnumShellState` in `probe_shell_windows`.
    let state = unsafe { &mut *(lparam.0 as *mut EnumShellState) };

    // SAFETY: Standard Win32 child/sibling lookup.
    unsafe {
        if let Ok(def_view) = FindWindowExW(Some(hwnd), None, w!("SHELLDLL_DefView"), PCWSTR::null())
            && !def_view.0.is_null()
        {
            state.shell_def_view = Some(def_view);
            if let Ok(workerw) = FindWindowExW(None, Some(hwnd), w!("WorkerW"), PCWSTR::null())
                && !workerw.0.is_null()
            {
                state.sibling_workerw = Some(workerw);
            }
            return BOOL(0);
        }
    }

    BOOL(1)
}

fn send_spawn_workerw(progman: HWND, wparam: usize, lparam: isize) {
    let mut result: usize = 0;
    // SAFETY: `progman` is a valid HWND obtained from `FindWindowW`.
    unsafe {
        let _ = SendMessageTimeoutW(
            progman,
            WM_SPAWN_WORKERW,
            WPARAM(wparam),
            LPARAM(lparam),
            SMTO_NORMAL,
            1000,
            Some(&mut result),
        );
    }
}

fn probe_shell_windows(progman: HWND) -> Option<DesktopHost> {
    let mut state = EnumShellState {
        shell_def_view: None,
        sibling_workerw: None,
    };

    // SAFETY: `state` lives for the entire synchronous `EnumWindows` invocation.
    unsafe {
        let _ = EnumWindows(
            Some(enum_windows_proc),
            LPARAM(&mut state as *mut EnumShellState as isize),
        );
    }

    // SAFETY: Read-only style & direct child checks on `Progman`.
    let (has_no_redirection, child_def_view, child_workerw) = unsafe {
        let ex_style = GetWindowLongW(progman, GWL_EXSTYLE) as u32;
        let has_no_redirection = (ex_style & WS_EX_NOREDIRECTIONBITMAP.0) != 0;
        let child_def_view = FindWindowExW(
            Some(progman),
            None,
            w!("SHELLDLL_DefView"),
            PCWSTR::null(),
        )
        .ok()
        .filter(|h| !h.0.is_null());
        let child_workerw = FindWindowExW(Some(progman), None, w!("WorkerW"), PCWSTR::null())
            .ok()
            .filter(|h| !h.0.is_null());
        (has_no_redirection, child_def_view, child_workerw)
    };

    let shell_def_view = state.shell_def_view.or(child_def_view);

    // Never attach before `SHELLDLL_DefView` exists; during cold Windows 11 boot, `Progman`
    // gets `WS_EX_NOREDIRECTIONBITMAP` before Explorer finishes creating desktop icons & WorkerW.
    shell_def_view?;

    if has_no_redirection || (state.sibling_workerw.is_none() && child_workerw.is_some()) {
        return Some(DesktopHost {
            parent: progman,
            shell_def_view,
            background_workerw: child_workerw,
            mode: DesktopMode::RaisedProgman,
        });
    }

    if let Some(workerw) = state.sibling_workerw {
        return Some(DesktopHost {
            parent: workerw,
            shell_def_view,
            background_workerw: Some(workerw),
            mode: DesktopMode::ClassicWorkerW,
        });
    }

    None
}

/// Discovers the desktop host behind desktop icons, using an extended retry window during
/// cold Windows boot (`--autostart`) while Explorer finishes initializing `Progman`,
/// `SHELLDLL_DefView`, and `WorkerW`.
pub fn discover_desktop_host(is_autostart: bool) -> Result<DesktopHost> {
    let max_attempts: usize = if is_autostart { 60 } else { 15 };
    let delay = Duration::from_millis(if is_autostart { 500 } else { 350 });
    let wait_for_workerw_until = if is_autostart { 24 } else { 5 };

    for attempt in 0..max_attempts {
        if let Some(host) = try_discover_once() {
            // During early boot in `RaisedProgman`, wait briefly until Explorer spawns its
            // child `WorkerW` wallpaper canvas so we stack cleanly above it on the first try.
            if host.mode == DesktopMode::RaisedProgman
                && host.background_workerw.is_none()
                && attempt < wait_for_workerw_until
            {
                thread::sleep(delay);
                continue;
            }
            return Ok(host);
        }
        if attempt + 1 < max_attempts {
            thread::sleep(delay);
        }
    }
    Err(AppError::Desktop(
        "Failed to locate desktop WorkerW / Progman layer behind SHELLDLL_DefView".into(),
    ))
}

/// Non-invasive shell probe that reads `Progman`'s current children without sending `0x052C`
/// (safe to run while a DXGI `FLIP_DISCARD` swapchain is actively bound).
fn probe_current_host_without_spawn() -> Option<DesktopHost> {
    // SAFETY: Read-only lookup of `Progman` and its child windows.
    let progman = unsafe { FindWindowW(w!("Progman"), PCWSTR::null()) }.ok()?;
    if progman.0.is_null() {
        return None;
    }
    probe_shell_windows(progman)
}

fn try_discover_once() -> Option<DesktopHost> {
    // SAFETY: Queries `Progman` desktop shell window.
    let progman = unsafe { FindWindowW(w!("Progman"), PCWSTR::null()) }.ok()?;
    if progman.0.is_null() {
        return None;
    }

    send_spawn_workerw(progman, 0x0000_000D, 0x0000_0001);
    if let Some(host) = probe_shell_windows(progman) {
        return Some(host);
    }

    send_spawn_workerw(progman, 0, 0);
    probe_shell_windows(progman)
}

fn screen_to_parent_client(parent: HWND, bounds: DesktopBounds) -> DesktopBounds {
    let mut points = [
        POINT {
            x: bounds.x,
            y: bounds.y,
        },
        POINT {
            x: bounds.x + bounds.width,
            y: bounds.y + bounds.height,
        },
    ];
    // SAFETY: Valid mutable slice of 2 `POINT`s passed to `MapWindowPoints`.
    unsafe {
        let _ = MapWindowPoints(None, Some(parent), &mut points);
    }
    DesktopBounds {
        x: points[0].x,
        y: points[0].y,
        width: (points[1].x - points[0].x).max(1),
        height: (points[1].y - points[0].y).max(1),
    }
}

fn ensure_classes_registered() -> Result<()> {
    if CLASSES_REGISTERED.load(Ordering::Acquire) {
        return Ok(());
    }

    // SAFETY: Registers both our wallpaper surface and hidden top-level IPC/event bridge classes.
    unsafe {
        let hinstance = GetModuleHandleW(PCWSTR::null())?;
        let taskbar_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        TASKBAR_CREATED_MSG.store(taskbar_msg, Ordering::Release);

        let black_brush = HBRUSH(GetStockObject(BLACK_BRUSH).0);
        let wp_wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_OWNDC,
            lpfnWndProc: Some(wallpaper_wnd_proc),
            hInstance: hinstance.into(),
            hbrBackground: black_brush,
            lpszClassName: WALLPAPER_CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassExW(&wp_wc) == 0 {
            return Err(AppError::Desktop(
                "RegisterClassExW failed for wallpaper surface".into(),
            ));
        }

        let bridge_wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(event_bridge_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: EVENT_BRIDGE_CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassExW(&bridge_wc) == 0 {
            return Err(AppError::Desktop(
                "RegisterClassExW failed for event bridge".into(),
            ));
        }
    }

    CLASSES_REGISTERED.store(true, Ordering::Release);
    Ok(())
}

unsafe extern "system" fn wallpaper_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn event_bridge_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_msg = TASKBAR_CREATED_MSG.load(Ordering::Acquire);
    if taskbar_msg != 0 && msg == taskbar_msg {
        // SAFETY: Posts wake notification to our own message queue.
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_APP_EXPLORER_RESTARTED, WPARAM(0), LPARAM(0));
        }
        return LRESULT(0);
    }

    match msg {
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            // SAFETY: Posts display geometry change notification to our main loop.
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_APP_DISPLAY_CHANGED, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            // When Windows boot / Spotlight / Theme refreshes the static desktop wallpaper,
            // Explorer may reorder `WorkerW` above our surface. Re-assert our Z-order immediately.
            if wparam.0 == 0 || wparam.0 == SPI_SETDESKWALLPAPER.0 as usize {
                // SAFETY: Posts async Z-order verification message to our main loop.
                unsafe {
                    let _ = PostMessageW(
                        Some(hwnd),
                        WM_APP_ENSURE_WALLPAPER_ZORDER,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            LRESULT(0)
        }
        WM_CLOSE | WM_ENDSESSION => {
            // SAFETY: Triggers clean daemon shutdown on Windows logoff/shutdown.
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Hidden top-level window receiving broadcast display/shell notifications, hotkeys, and GUI IPC.
pub struct EventBridgeWindow {
    hwnd: HWND,
}

impl EventBridgeWindow {
    pub fn create() -> Result<Self> {
        ensure_classes_registered()?;
        // SAFETY: Creates a zero-size hidden top-level message window.
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(PCWSTR::null())?;
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                EVENT_BRIDGE_CLASS_NAME,
                w!("LumeDeskEventBridge"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinstance.into()),
                None,
            )?
        };
        if hwnd.0.is_null() {
            return Err(AppError::Desktop(
                "CreateWindowExW returned null for EventBridgeWindow".into(),
            ));
        }
        Ok(Self { hwnd })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn hwnd_raw(&self) -> isize {
        self.hwnd.0 as isize
    }
}

impl Drop for EventBridgeWindow {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            // SAFETY: Destroys our owned hidden event bridge HWND.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND(std::ptr::null_mut());
        }
    }
}

/// RAII borderless wallpaper window embedded behind desktop icons.
pub struct WallpaperWindow {
    hwnd: HWND,
    host: DesktopHost,
    bounds: DesktopBounds,
    span_all_monitors: bool,
    visible: bool,
    destroyed: bool,
}

impl WallpaperWindow {
    pub fn create(
        span_all_monitors: bool,
        initially_visible: bool,
        is_autostart: bool,
    ) -> Result<Self> {
        ensure_classes_registered()?;
        let host = discover_desktop_host(is_autostart)?;
        let bounds = target_bounds(span_all_monitors);

        let mut ex_style = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        if host.mode == DesktopMode::RaisedProgman {
            ex_style |= WS_EX_LAYERED | WS_EX_TRANSPARENT;
        }

        // SAFETY: Standard Win32 window creation with registered class.
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(PCWSTR::null())?;
            CreateWindowExW(
                ex_style,
                WALLPAPER_CLASS_NAME,
                w!("LumeDesk Wallpaper Surface"),
                WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
                None,
                None,
                Some(hinstance.into()),
                None,
            )?
        };

        if hwnd.0.is_null() {
            return Err(AppError::Desktop(
                "CreateWindowExW returned null for WallpaperWindow".into(),
            ));
        }

        let mut win = Self {
            hwnd,
            host,
            bounds,
            span_all_monitors,
            visible: initially_visible,
            destroyed: false,
        };

        if let Err(err) = win.attach_to_host() {
            win.restore_and_destroy();
            return Err(err);
        }

        safety::register_wallpaper_handles(win.hwnd, win.host.parent, win.host.background_workerw);
        debug_log(&format!(
            "Wallpaper surface attached (mode={:?}, visible={}, {}x{} at {},{}, def_view=0x{:X}, workerw=0x{:X})",
            win.host.mode,
            initially_visible,
            bounds.width,
            bounds.height,
            bounds.x,
            bounds.y,
            win.host.shell_def_view.map(|h| h.0 as usize).unwrap_or(0),
            win.host
                .background_workerw
                .map(|h| h.0 as usize)
                .unwrap_or(0),
        ));

        Ok(win)
    }

    fn attach_to_host(&mut self) -> Result<()> {
        let client_bounds = screen_to_parent_client(self.host.parent, self.bounds);

        // SAFETY: Styles and parents our owned HWND inside the discovered shell host.
        unsafe {
            let mut ex_style = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            if self.host.mode == DesktopMode::RaisedProgman {
                ex_style |= WS_EX_LAYERED | WS_EX_TRANSPARENT;
            }
            SetWindowLongW(self.hwnd, GWL_EXSTYLE, ex_style.0 as i32);

            if self.host.mode == DesktopMode::RaisedProgman {
                let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), 255, LWA_ALPHA);
            }

            let mut child_style = WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN;
            if self.visible {
                child_style |= WS_VISIBLE;
            }
            SetWindowLongW(self.hwnd, GWL_STYLE, child_style.0 as i32);

            // `SetParent` returns the previous parent (NULL for new top-level windows), which
            // `windows-rs` wraps as `Err` even on success. Verify attachment via `GetAncestor`.
            SetLastError(NO_ERROR);
            let set_res = SetParent(self.hwnd, Some(self.host.parent));
            let last_err = GetLastError();
            if GetAncestor(self.hwnd, GA_PARENT) != self.host.parent {
                return Err(match set_res {
                    Err(err) if last_err != NO_ERROR => AppError::Windows(err),
                    _ => AppError::Desktop(format!(
                        "SetParent did not attach to desktop host (last_error={last_err:?})"
                    )),
                });
            }

            let show_flags = if self.visible {
                SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW
            } else {
                SWP_NOACTIVATE | SWP_FRAMECHANGED
            };

            match self.host.mode {
                DesktopMode::RaisedProgman => {
                    let insert_after = self
                        .host
                        .shell_def_view
                        .filter(|&def_view| GetAncestor(def_view, GA_PARENT) == self.host.parent)
                        .unwrap_or(HWND_BOTTOM);

                    if SetWindowPos(
                        self.hwnd,
                        Some(insert_after),
                        client_bounds.x,
                        client_bounds.y,
                        client_bounds.width,
                        client_bounds.height,
                        show_flags,
                    )
                    .is_err()
                    {
                        SetWindowPos(
                            self.hwnd,
                            None,
                            client_bounds.x,
                            client_bounds.y,
                            client_bounds.width,
                            client_bounds.height,
                            show_flags | SWP_NOZORDER,
                        )?;
                    }

                    if let Some(workerw) = self.host.background_workerw {
                        let _ = SetWindowPos(
                            workerw,
                            Some(self.hwnd),
                            0,
                            0,
                            0,
                            0,
                            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                        );
                    }
                }
                DesktopMode::ClassicWorkerW => {
                    SetWindowPos(
                        self.hwnd,
                        Some(HWND_TOP),
                        client_bounds.x,
                        client_bounds.y,
                        client_bounds.width,
                        client_bounds.height,
                        show_flags,
                    )?;
                }
            }

            if self.visible {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                let _ = UpdateWindow(self.hwnd);
            } else {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }

        Ok(())
    }

    pub fn set_visible(&mut self, visible: bool) {
        if self.visible == visible || self.destroyed || self.hwnd.0.is_null() {
            return;
        }
        self.visible = visible;
        // SAFETY: Toggles visibility of our owned wallpaper HWND.
        unsafe {
            if visible {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                let _ = UpdateWindow(self.hwnd);
            } else {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                safety::refresh_shell_wallpaper(
                    Some(self.host.parent),
                    self.host.background_workerw,
                );
            }
        }
    }

    pub fn update_layout(&mut self, span_all_monitors: bool) -> Result<DesktopBounds> {
        self.span_all_monitors = span_all_monitors;
        let new_bounds = target_bounds(span_all_monitors);
        let client_bounds = screen_to_parent_client(self.host.parent, new_bounds);
        let flags = if self.visible {
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW
        } else {
            SWP_NOACTIVATE | SWP_NOZORDER
        };

        // SAFETY: Repositions our owned child wallpaper window inside its host.
        unsafe {
            SetWindowPos(
                self.hwnd,
                None,
                client_bounds.x,
                client_bounds.y,
                client_bounds.width,
                client_bounds.height,
                flags,
            )?;
        }

        self.bounds = new_bounds;
        Ok(new_bounds)
    }

    pub fn reattach(&mut self) -> Result<DesktopBounds> {
        self.host = discover_desktop_host(false)?;
        self.bounds = target_bounds(self.span_all_monitors);
        self.attach_to_host()?;
        safety::register_wallpaper_handles(self.hwnd, self.host.parent, self.host.background_workerw);
        Ok(self.bounds)
    }

    /// Re-verifies parent attachment and Z-order beneath `SHELLDLL_DefView` (called after boot
    /// stabilization timers, `WM_SETTINGCHANGE`, and whenever the desktop becomes visible).
    ///
    /// IMPORTANT: When already parented to `self.host.parent`, only adjusts Z-order via
    /// `SetWindowPos` — never re-calling `SetParent` or `SetLayeredWindowAttributes` over an
    /// active DXGI `FLIP_DISCARD` swapchain. Returns `true` if a full reparent (`reattach`) was
    /// required so the caller can recreate the DXGI swapchain cleanly.
    pub fn ensure_z_order(&mut self) -> bool {
        if self.destroyed || self.hwnd.0.is_null() {
            return false;
        }

        // SAFETY: Verifies host handle validity and current parent attachment.
        let still_attached = unsafe {
            IsWindow(Some(self.host.parent)).as_bool()
                && GetAncestor(self.hwnd, GA_PARENT) == self.host.parent
        };

        if !still_attached {
            debug_log("Wallpaper parent changed or destroyed; re-attaching to desktop host");
            return self.reattach().is_ok();
        }

        // Refresh `shell_def_view` / `background_workerw` handles non-invasively (no `0x052C`
        // broadcast unless Explorer spawned a brand-new host).
        if let Some(fresh) = probe_current_host_without_spawn() {
            if fresh.parent != self.host.parent {
                debug_log("Desktop host parent changed; re-attaching wallpaper surface");
                return self.reattach().is_ok();
            }
            self.host.shell_def_view = fresh.shell_def_view.or(self.host.shell_def_view);
            self.host.background_workerw =
                fresh.background_workerw.or(self.host.background_workerw);
        }

        // SAFETY: Swapchain-safe Z-order restack only (no `SetParent` / style mutations).
        unsafe {
            match self.host.mode {
                DesktopMode::RaisedProgman => {
                    if let Some(def_view) = self.host.shell_def_view
                        && GetAncestor(def_view, GA_PARENT) == self.host.parent
                    {
                        let flags = if self.visible {
                            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW
                        } else {
                            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE
                        };
                        let _ = SetWindowPos(self.hwnd, Some(def_view), 0, 0, 0, 0, flags);
                    }
                    if let Some(workerw) = self.host.background_workerw
                        && IsWindow(Some(workerw)).as_bool()
                    {
                        let _ = SetWindowPos(
                            workerw,
                            Some(self.hwnd),
                            0,
                            0,
                            0,
                            0,
                            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                        );
                    }
                }
                DesktopMode::ClassicWorkerW => {
                    let flags = if self.visible {
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW
                    } else {
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE
                    };
                    let _ = SetWindowPos(self.hwnd, Some(HWND_TOP), 0, 0, 0, 0, flags);
                }
            }

            if self.visible && !IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                let _ = UpdateWindow(self.hwnd);
            }
        }

        false
    }

    pub fn hwnd_raw(&self) -> isize {
        self.hwnd.0 as isize
    }

    pub fn bounds(&self) -> DesktopBounds {
        self.bounds
    }

    pub fn screen_rect(&self) -> RECT {
        RECT {
            left: self.bounds.x,
            top: self.bounds.y,
            right: self.bounds.x + self.bounds.width,
            bottom: self.bounds.y + self.bounds.height,
        }
    }

    pub fn restore_and_destroy(&mut self) {
        if self.destroyed {
            return;
        }
        self.destroyed = true;
        safety::clear_wallpaper_handles();

        // SAFETY: Hides, detaches, and destroys our owned HWND cleanly.
        unsafe {
            if !self.hwnd.0.is_null() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                let _ = SetParent(self.hwnd, None);
                let _ = DestroyWindow(self.hwnd);
                self.hwnd = HWND(std::ptr::null_mut());
            }
        }

        safety::refresh_shell_wallpaper(Some(self.host.parent), self.host.background_workerw);
    }
}

impl Drop for WallpaperWindow {
    fn drop(&mut self) {
        self.restore_and_destroy();
    }
}

// ================================================================================================
// Hardware-Accelerated Media Foundation + Direct3D 11 Video Engine (Lazy-Init for Minimal RAM)
// ================================================================================================

const MIN_FPS_CAP: u32 = 5;
const MAX_FPS_CAP: u32 = 144;

struct PlayerControl {
    pending_video: Option<Option<PathBuf>>,
    pending_resize: Option<(u32, u32)>,
    pending_fps_cap: Option<u32>,
    pending_muted: Option<bool>,
    pending_reset: bool,
    enabled: bool,
    has_video: bool,
    user_paused: bool,
    auto_paused: bool,
    shutdown: bool,
}

impl PlayerControl {
    fn should_play(&self) -> bool {
        self.enabled && self.has_video && !self.user_paused && !self.auto_paused && !self.shutdown
    }

    fn compute_status(&self) -> WallpaperStatus {
        if !self.enabled {
            WallpaperStatus::Disabled
        } else if !self.has_video {
            WallpaperStatus::Idle
        } else if self.user_paused {
            WallpaperStatus::Paused
        } else if self.auto_paused {
            WallpaperStatus::AutoPaused
        } else {
            WallpaperStatus::Playing
        }
    }
}

struct EngineSignals {
    metadata_ready: AtomicBool,
    ended: AtomicBool,
    last_error: AtomicU32,
    wake: Arc<(Mutex<PlayerControl>, Condvar)>,
}

impl EngineSignals {
    fn new(wake: Arc<(Mutex<PlayerControl>, Condvar)>) -> Self {
        Self {
            metadata_ready: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            last_error: AtomicU32::new(0),
            wake,
        }
    }

    fn reset(&self) {
        self.metadata_ready.store(false, Ordering::Release);
        self.ended.store(false, Ordering::Release);
        self.last_error.store(0, Ordering::Release);
    }

    fn notify(&self) {
        self.wake.1.notify_all();
    }
}

#[implement(IMFMediaEngineNotify)]
struct MediaEngineCallback {
    signals: Arc<EngineSignals>,
}

impl IMFMediaEngineNotify_Impl for MediaEngineCallback_Impl {
    fn EventNotify(&self, event: u32, param1: usize, _param2: u32) -> windows::core::Result<()> {
        let ev = MF_MEDIA_ENGINE_EVENT(event as i32);
        if ev == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA || ev == MF_MEDIA_ENGINE_EVENT_CANPLAY {
            self.signals.metadata_ready.store(true, Ordering::Release);
            self.signals.notify();
        } else if ev == MF_MEDIA_ENGINE_EVENT_ENDED {
            self.signals.ended.store(true, Ordering::Release);
            self.signals.notify();
        } else if ev == MF_MEDIA_ENGINE_EVENT_ERROR {
            self.signals
                .last_error
                .store(param1 as u32, Ordering::Release);
            debug_log(&format!("Media Foundation playback error (code={param1})"));
            self.signals.notify();
        }
        Ok(())
    }
}

struct MtaComGuard(bool);

impl MtaComGuard {
    fn init() -> Result<Self> {
        // SAFETY: Initializes MTA COM on the dedicated player worker thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self(true))
        } else {
            Err(AppError::Windows(windows::core::Error::from(hr)))
        }
    }
}

impl Drop for MtaComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Paired with `CoInitializeEx` on this worker thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

struct MediaFoundationGuard;

impl MediaFoundationGuard {
    fn startup() -> Result<Self> {
        // SAFETY: Minimal Media Foundation startup (`MFSTARTUP_LITE`).
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
        }
        Ok(Self)
    }
}

impl Drop for MediaFoundationGuard {
    fn drop(&mut self) {
        // SAFETY: Paired with `MFStartup`.
        unsafe {
            let _ = MFShutdown();
        }
    }
}

/// Owned GPU decoding & swapchain resources; ordered so dependents drop before `device`.
struct GpuMediaPipeline {
    engine: IMFMediaEngine,
    _dxgi_manager: IMFDXGIDeviceManager,
    swap_chain: IDXGISwapChain1,
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    _mf_guard: MediaFoundationGuard,
    signals: Arc<EngineSignals>,
    surface_width: u32,
    surface_height: u32,
    video_size: Option<(u32, u32)>,
    last_pts: i64,
    is_playing: bool,
    source_loaded: bool,
    muted: bool,
    shut_down: bool,
    video_loaded_at: Option<Instant>,
    trimmed_after_load: bool,
}

impl GpuMediaPipeline {
    fn create(
        hwnd: HWND,
        width: u32,
        height: u32,
        muted: bool,
        signals: Arc<EngineSignals>,
    ) -> Result<Self> {
        let mf_guard = MediaFoundationGuard::startup()?;
        let width = width.max(1);
        let height = height.max(1);

        let (device, context) = create_d3d11_device()?;

        // SAFETY: Enables thread-safe D3D11 access for Media Foundation's DXVA threads.
        unsafe {
            let multithread: ID3D11Multithread = device.cast()?;
            let _ = multithread.SetMultithreadProtected(true);
        }

        let swap_chain = create_swap_chain(&device, hwnd, width, height)?;

        // SAFETY: Binds D3D11 device to Media Foundation's DXGI Device Manager.
        let dxgi_manager = unsafe {
            let mut reset_token: u32 = 0;
            let mut manager: Option<IMFDXGIDeviceManager> = None;
            MFCreateDXGIDeviceManager(&mut reset_token, &mut manager)?;
            let manager = manager.ok_or_else(|| {
                AppError::Player("MFCreateDXGIDeviceManager returned null".into())
            })?;
            manager.ResetDevice(&device, reset_token)?;
            manager
        };

        // SAFETY: Creates `IMFMediaEngine` in zero-copy Frame-Server mode.
        let engine = unsafe {
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 4)?;
            let attrs =
                attrs.ok_or_else(|| AppError::Player("MFCreateAttributes returned null".into()))?;

            let callback: IMFMediaEngineNotify = MediaEngineCallback {
                signals: Arc::clone(&signals),
            }
            .into();

            attrs.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &callback)?;
            attrs.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &dxgi_manager)?;
            attrs.SetUINT32(
                &MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
                DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32,
            )?;

            let engine = factory.CreateInstance(0, &attrs)?;
            engine.SetAutoPlay(false)?;
            engine.SetLoop(true)?;
            engine.SetMuted(muted)?;
            engine
        };

        Ok(Self {
            engine,
            _dxgi_manager: dxgi_manager,
            swap_chain,
            context,
            device,
            _mf_guard: mf_guard,
            signals,
            surface_width: width,
            surface_height: height,
            video_size: None,
            last_pts: i64::MIN,
            is_playing: false,
            source_loaded: false,
            muted,
            shut_down: false,
            video_loaded_at: None,
            trimmed_after_load: false,
        })
    }

    fn load_video(&mut self, path: &Path) -> Result<()> {
        self.pause_and_trim();
        self.signals.reset();
        self.video_size = None;
        self.last_pts = i64::MIN;
        self.source_loaded = false;

        if !path.is_file() {
            return Err(AppError::Player(format!(
                "Video file not found: {}",
                path.display()
            )));
        }

        let path_str = path.to_string_lossy();
        let url_bstr = BSTR::from(path_str.as_ref());

        // Prefer byte-stream loading so spaces, Unicode, `#`, or `%` paths always succeed.
        let loaded_via_stream = unsafe {
            let mut wide: Vec<u16> = path_str.encode_utf16().collect();
            wide.push(0);
            if let (Ok(engine_ex), Ok(byte_stream)) = (
                self.engine.cast::<IMFMediaEngineEx>(),
                MFCreateFile(
                    MF_ACCESSMODE_READ,
                    MF_OPENMODE_FAIL_IF_NOT_EXIST,
                    MF_FILEFLAGS_NONE,
                    PCWSTR(wide.as_ptr()),
                ),
            ) {
                engine_ex
                    .SetSourceFromByteStream(&byte_stream, &url_bstr)
                    .is_ok()
            } else {
                false
            }
        };

        // SAFETY: Valid COM calls on owned `IMFMediaEngine`.
        unsafe {
            if !loaded_via_stream {
                self.engine.SetSource(&url_bstr)?;
            }
            self.engine.SetLoop(true)?;
            self.engine.SetMuted(self.muted)?;
            self.engine.Load()?;
        }

        self.source_loaded = true;
        self.video_loaded_at = Some(Instant::now());
        self.trimmed_after_load = false;
        debug_log(&format!("Loaded wallpaper video: {}", path.display()));
        Ok(())
    }

    fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        // SAFETY: Valid COM call on owned `IMFMediaEngine`.
        unsafe {
            let _ = self.engine.SetMuted(muted);
        }
    }

    fn ensure_playing(&mut self) {
        if !self.source_loaded || self.is_playing {
            return;
        }
        // SAFETY: Resumes GPU decode & playback clock.
        unsafe {
            if self.engine.Play().is_ok() {
                self.is_playing = true;
            }
        }
    }

    fn pause_and_trim(&mut self) {
        if self.is_playing {
            // SAFETY: Halts Media Foundation decode so GPU drops to 0%.
            unsafe {
                let _ = self.engine.Pause();
            }
            self.is_playing = false;
        }

        // SAFETY: Flushes D3D11 context and trims DXGI/process working set memory.
        unsafe {
            self.context.ClearState();
            self.context.Flush();
            if let Ok(dxgi_dev3) = self.device.cast::<IDXGIDevice3>() {
                dxgi_dev3.Trim();
            }
        }
        safety::trim_process_working_set();
    }

    fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        let width = width.max(1);
        let height = height.max(1);
        if width == self.surface_width && height == self.surface_height {
            return Ok(());
        }

        // SAFETY: Backbuffer references are transient and already dropped before `ResizeBuffers`.
        unsafe {
            self.context.ClearState();
            self.context.Flush();
            self.swap_chain.ResizeBuffers(
                0,
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                windows::Win32::Graphics::Dxgi::DXGI_SWAP_CHAIN_FLAG(0),
            )?;
        }

        self.surface_width = width;
        self.surface_height = height;
        self.last_pts = i64::MIN;
        Ok(())
    }

    fn tick_and_render(&mut self) -> Result<bool> {
        if !self.source_loaded {
            return Ok(false);
        }

        if self.signals.ended.swap(false, Ordering::AcqRel) {
            // SAFETY: Seamless-loop fallback seek to timestamp 0.
            unsafe {
                let _ = self.engine.SetCurrentTime(0.0);
                let _ = self.engine.Play();
            }
            self.last_pts = i64::MIN;
        }

        if self.video_size.is_none() && self.signals.metadata_ready.load(Ordering::Acquire) {
            let mut vw = 0u32;
            let mut vh = 0u32;
            // SAFETY: Queries decoded native video resolution.
            unsafe {
                if self
                    .engine
                    .GetNativeVideoSize(Some(&mut vw), Some(&mut vh))
                    .is_ok()
                    && vw > 0
                    && vh > 0
                {
                    self.video_size = Some((vw, vh));
                }
            }
        }

        // SAFETY: Queries whether a fresh decoded video frame is ready.
        let pts = unsafe {
            match self.engine.OnVideoStreamTick() {
                Ok(pts) => pts,
                Err(_) => return Ok(false),
            }
        };

        if pts < 0 || pts == self.last_pts {
            return Ok(false);
        }

        let src_rect = compute_cover_crop(self.video_size, self.surface_width, self.surface_height);
        let dst_rect = RECT {
            left: 0,
            top: 0,
            right: self.surface_width as i32,
            bottom: self.surface_height as i32,
        };
        let border = MFARGB {
            rgbBlue: 0,
            rgbGreen: 0,
            rgbRed: 0,
            rgbAlpha: 255,
        };

        // SAFETY: GPU-to-GPU DXVA blit straight to the DXGI backbuffer.
        let hr = unsafe {
            let backbuffer: ID3D11Texture2D = self.swap_chain.GetBuffer(0)?;
            let backbuffer_unk: IUnknown = backbuffer.cast()?;
            self.engine.TransferVideoFrame(
                &backbuffer_unk,
                Some(&src_rect),
                &dst_rect,
                Some(&border),
            )?;
            drop(backbuffer_unk);
            drop(backbuffer);
            self.swap_chain.Present(0, DXGI_PRESENT(0))
        };

        if hr == DXGI_ERROR_DEVICE_REMOVED || hr == DXGI_ERROR_DEVICE_RESET {
            return Err(AppError::Windows(windows::core::Error::from(hr)));
        }

        self.last_pts = pts;

        // One-time post-load memory trim once Media Foundation finishes codec/demuxer probing,
        // keeping active-playback working set well under 30 MB.
        if !self.trimmed_after_load
            && let Some(loaded_at) = self.video_loaded_at
            && loaded_at.elapsed() >= Duration::from_millis(2_500)
        {
            self.trimmed_after_load = true;
            safety::trim_process_working_set();
        }

        Ok(true)
    }

    fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.pause_and_trim();
        // SAFETY: Breaks COM reference cycles in `IMFMediaEngine` immediately.
        unsafe {
            let _ = self.engine.Shutdown();
        }
    }
}

impl Drop for GpuMediaPipeline {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn create_d3d11_device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    const FEATURE_LEVELS: [D3D_FEATURE_LEVEL; 4] = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];

    let attempts: [(D3D_DRIVER_TYPE, D3D11_CREATE_DEVICE_FLAG); 3] = [
        (
            D3D_DRIVER_TYPE_HARDWARE,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
        ),
        (D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_BGRA_SUPPORT),
        (D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT),
    ];

    let mut last_err = None;
    for (driver_type, flags) in attempts {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        // SAFETY: Standard D3D11 device creation.
        let res = unsafe {
            D3D11CreateDevice(
                None,
                driver_type,
                windows::Win32::Foundation::HMODULE::default(),
                flags,
                Some(&FEATURE_LEVELS),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };
        match (res, device, context) {
            (Ok(()), Some(dev), Some(ctx)) => return Ok((dev, ctx)),
            (Err(err), _, _) => last_err = Some(err),
            _ => {}
        }
    }

    Err(last_err
        .map(AppError::Windows)
        .unwrap_or_else(|| AppError::Player("D3D11CreateDevice failed".into())))
}

fn create_swap_chain(
    device: &ID3D11Device,
    hwnd: HWND,
    width: u32,
    height: u32,
) -> Result<IDXGISwapChain1> {
    // SAFETY: Creates DXGI swapchain for the embedded desktop child window.
    unsafe {
        let dxgi_device: IDXGIDevice = device.cast()?;
        let adapter = dxgi_device.GetAdapter()?;
        let factory: IDXGIFactory2 = adapter.GetParent()?;

        let flip_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: 0,
        };

        let swap_chain = match factory.CreateSwapChainForHwnd(device, hwnd, &flip_desc, None, None)
        {
            Ok(sc) => sc,
            Err(_) => {
                let legacy_desc = DXGI_SWAP_CHAIN_DESC1 {
                    BufferCount: 1,
                    SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
                    ..flip_desc
                };
                factory.CreateSwapChainForHwnd(device, hwnd, &legacy_desc, None, None)?
            }
        };

        let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
        Ok(swap_chain)
    }
}

/// Computes an aspect-ratio-preserving center-crop ("cover") normalized rect.
pub(crate) fn compute_cover_crop(
    video_size: Option<(u32, u32)>,
    surface_width: u32,
    surface_height: u32,
) -> MFVideoNormalizedRect {
    let Some((vw, vh)) = video_size else {
        return MFVideoNormalizedRect {
            left: 0.0,
            top: 0.0,
            right: 1.0,
            bottom: 1.0,
        };
    };

    if vw == 0 || vh == 0 || surface_width == 0 || surface_height == 0 {
        return MFVideoNormalizedRect {
            left: 0.0,
            top: 0.0,
            right: 1.0,
            bottom: 1.0,
        };
    }

    let video_aspect = vw as f32 / vh as f32;
    let screen_aspect = surface_width as f32 / surface_height as f32;

    if (video_aspect - screen_aspect).abs() < 0.005 {
        return MFVideoNormalizedRect {
            left: 0.0,
            top: 0.0,
            right: 1.0,
            bottom: 1.0,
        };
    }

    if video_aspect > screen_aspect {
        let visible_w = (screen_aspect / video_aspect).clamp(0.05, 1.0);
        let margin = (1.0 - visible_w) * 0.5;
        MFVideoNormalizedRect {
            left: margin,
            top: 0.0,
            right: 1.0 - margin,
            bottom: 1.0,
        }
    } else {
        let visible_h = (video_aspect / screen_aspect).clamp(0.05, 1.0);
        let margin = (1.0 - visible_h) * 0.5;
        MFVideoNormalizedRect {
            left: 0.0,
            top: margin,
            right: 1.0,
            bottom: 1.0 - margin,
        }
    }
}

/// Lightweight cloneable handle allowing `monitor.rs` to toggle auto-pause directly.
#[derive(Clone)]
pub struct WallpaperAutoPauseHandle {
    shared: Arc<(Mutex<PlayerControl>, Condvar)>,
    status: Arc<AtomicU8>,
}

impl WallpaperAutoPauseHandle {
    pub fn set_auto_paused(&self, paused: bool) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut state) = lock.lock()
            && state.auto_paused != paused
        {
            state.auto_paused = paused;
            self.status
                .store(state.compute_status() as u8, Ordering::Release);
            cvar.notify_all();
        }
    }
}

/// Thread-safe handle managing the lazy-initialized hardware video wallpaper engine.
pub struct WallpaperEngine {
    shared: Arc<(Mutex<PlayerControl>, Condvar)>,
    status: Arc<AtomicU8>,
    current_video: Option<PathBuf>,
    current_fps_cap: u32,
    current_muted: bool,
    thread: Option<JoinHandle<()>>,
}

impl WallpaperEngine {
    pub fn spawn(hwnd_raw: isize, width: u32, height: u32, cfg: &WallpaperConfig) -> Result<Self> {
        let valid_video = cfg.video_path.clone().filter(|p| p.is_file());
        let has_video = valid_video.is_some();

        let initial_control = PlayerControl {
            pending_video: valid_video.clone().map(Some),
            pending_resize: None,
            pending_fps_cap: None,
            pending_muted: None,
            pending_reset: false,
            enabled: cfg.enabled,
            has_video,
            user_paused: false,
            auto_paused: false,
            shutdown: false,
        };
        let initial_status = initial_control.compute_status() as u8;

        let shared = Arc::new((Mutex::new(initial_control), Condvar::new()));
        let status = Arc::new(AtomicU8::new(initial_status));

        let worker_shared = Arc::clone(&shared);
        let worker_status = Arc::clone(&status);
        let fps_cap = cfg.fps_cap.clamp(MIN_FPS_CAP, MAX_FPS_CAP);
        let muted = cfg.muted;

        let handle = thread::Builder::new()
            .name("lumedesk-wallpaper".into())
            .spawn(move || {
                run_player_thread(
                    worker_shared,
                    worker_status,
                    hwnd_raw,
                    width,
                    height,
                    fps_cap,
                    muted,
                );
            })
            .map_err(|err| AppError::Player(format!("Failed to spawn wallpaper thread: {err}")))?;

        Ok(Self {
            shared,
            status,
            current_video: valid_video,
            current_fps_cap: fps_cap,
            current_muted: muted,
            thread: Some(handle),
        })
    }

    pub fn auto_pause_handle(&self) -> WallpaperAutoPauseHandle {
        WallpaperAutoPauseHandle {
            shared: Arc::clone(&self.shared),
            status: Arc::clone(&self.status),
        }
    }

    /// Applies updated `[wallpaper]` config dynamically on live-reload without waking an idle
    /// player thread unless wallpaper settings actually changed.
    pub fn apply_config(&mut self, cfg: &WallpaperConfig) -> bool {
        let valid_video = cfg.video_path.clone().filter(|p| p.is_file());
        let video_changed = valid_video != self.current_video;
        let next_fps = cfg.fps_cap.clamp(MIN_FPS_CAP, MAX_FPS_CAP);
        let fps_changed = next_fps != self.current_fps_cap;
        let muted_changed = cfg.muted != self.current_muted;

        self.current_video = valid_video.clone();
        self.current_fps_cap = next_fps;
        self.current_muted = cfg.muted;

        let (lock, cvar) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            let enabled_changed = state.enabled != cfg.enabled;
            state.enabled = cfg.enabled;
            state.has_video = valid_video.is_some();
            if fps_changed {
                state.pending_fps_cap = Some(next_fps);
            }
            if muted_changed {
                state.pending_muted = Some(cfg.muted);
            }
            if video_changed {
                state.pending_video = Some(valid_video);
                state.user_paused = false;
            }
            self.status
                .store(state.compute_status() as u8, Ordering::Release);
            if video_changed || fps_changed || muted_changed || enabled_changed {
                cvar.notify_all();
            }
        }

        cfg.enabled && self.current_video.is_some()
    }

    pub fn toggle_user_pause(&self) -> bool {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.user_paused = !state.user_paused;
            let paused = state.user_paused;
            self.status
                .store(state.compute_status() as u8, Ordering::Release);
            cvar.notify_all();
            paused
        } else {
            false
        }
    }

    pub fn resize(&self, width: u32, height: u32) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.pending_resize = Some((width.max(1), height.max(1)));
            cvar.notify_all();
        }
    }

    /// Forces the GPU swapchain & Media Foundation pipeline to recreate cleanly after the
    /// wallpaper HWND has been re-parented (e.g., Explorer restart or shell host change).
    pub fn reset_pipeline(&self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.pending_reset = true;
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

impl Drop for WallpaperEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_player_thread(
    shared: Arc<(Mutex<PlayerControl>, Condvar)>,
    status: Arc<AtomicU8>,
    hwnd_raw: isize,
    mut current_width: u32,
    mut current_height: u32,
    mut fps_cap: u32,
    mut muted: bool,
) {
    let _com = match MtaComGuard::init() {
        Ok(g) => g,
        Err(err) => {
            debug_log(&format!("Wallpaper COM init failed: {err}"));
            return;
        }
    };

    let hwnd = HWND(hwnd_raw as *mut c_void);
    let signals = Arc::new(EngineSignals::new(Arc::clone(&shared)));
    // Lazy-initialized: stays `None` (0 MB GPU/MF RAM!) until wallpaper is enabled AND visible.
    let mut pipeline: Option<GpuMediaPipeline> = None;
    let mut active_video: Option<PathBuf> = None;
    let mut video_needs_load = false;
    let (lock, cvar) = &*shared;

    loop {
        let (
            pending_video,
            pending_resize,
            pending_fps,
            pending_muted,
            pending_reset,
            enabled,
            should_play,
            shutdown,
        ) = {
            let mut guard = match lock.lock() {
                Ok(g) => g,
                Err(_) => break,
            };

            while !guard.shutdown
                && !guard.should_play()
                && guard.pending_video.is_none()
                && guard.pending_resize.is_none()
                && guard.pending_fps_cap.is_none()
                && guard.pending_muted.is_none()
                && !guard.pending_reset
            {
                // Release GPU/MF completely when wallpaper is disabled to keep RAM ultra-low.
                if !guard.enabled && pipeline.is_some() {
                    drop(guard);
                    pipeline = None;
                    safety::trim_process_working_set();
                    guard = match lock.lock() {
                        Ok(g) => g,
                        Err(_) => return,
                    };
                    continue;
                }

                if let Some(ref mut p) = pipeline
                    && p.is_playing
                {
                    drop(guard);
                    p.pause_and_trim();
                    guard = match lock.lock() {
                        Ok(g) => g,
                        Err(_) => return,
                    };
                    continue;
                }

                guard = match cvar.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }

            let reset = guard.pending_reset;
            guard.pending_reset = false;
            (
                guard.pending_video.take(),
                guard.pending_resize.take(),
                guard.pending_fps_cap.take(),
                guard.pending_muted.take(),
                reset,
                guard.enabled,
                guard.should_play(),
                guard.shutdown,
            )
        };

        if shutdown {
            break;
        }

        if pending_reset && pipeline.is_some() {
            pipeline = None;
            video_needs_load = active_video.is_some();
            safety::trim_process_working_set();
        }

        if let Some(new_fps) = pending_fps {
            fps_cap = new_fps.clamp(MIN_FPS_CAP, MAX_FPS_CAP);
        }

        if let Some(new_muted) = pending_muted {
            muted = new_muted;
            if let Some(ref mut p) = pipeline {
                p.set_muted(muted);
            }
        }

        if let Some((w, h)) = pending_resize {
            current_width = w;
            current_height = h;
            if let Some(ref mut p) = pipeline
                && let Err(err) = p.resize(w, h)
            {
                debug_log(&format!("Wallpaper swapchain resize failed: {err}"));
            }
        }

        if let Some(next_video) = pending_video {
            active_video = next_video;
            if active_video.is_none() {
                video_needs_load = false;
                pipeline = None;
                safety::trim_process_working_set();
            } else {
                // Defer actual GPU/MF allocation until `should_play == true` so booting behind
                // a maximized window or lock screen keeps RAM under 10 MB!
                video_needs_load = true;
            }
        }

        if !enabled {
            if pipeline.is_some() {
                pipeline = None;
                safety::trim_process_working_set();
            }
            continue;
        }

        if !should_play {
            if let Some(ref mut p) = pipeline {
                p.pause_and_trim();
            }
            continue;
        }

        // Lazily create pipeline and load video only when the desktop is actually visible.
        if pipeline.is_none()
            && let Some(path) = active_video.as_deref()
        {
            match GpuMediaPipeline::create(
                hwnd,
                current_width,
                current_height,
                muted,
                Arc::clone(&signals),
            ) {
                Ok(mut p) => {
                    if let Err(err) = p.load_video(path) {
                        debug_log(&format!("Wallpaper load error: {err}"));
                        if let Ok(mut guard) = lock.lock() {
                            guard.has_video = false;
                            status.store(guard.compute_status() as u8, Ordering::Release);
                        }
                    } else {
                        video_needs_load = false;
                        pipeline = Some(p);
                    }
                }
                Err(err) => {
                    debug_log(&format!("GPU pipeline init failed: {err}"));
                    thread::sleep(Duration::from_millis(500));
                    continue;
                }
            }
        } else if video_needs_load
            && let (Some(p), Some(path)) = (pipeline.as_mut(), active_video.as_deref())
        {
            if let Err(err) = p.load_video(path) {
                debug_log(&format!("Wallpaper load error: {err}"));
                if let Ok(mut guard) = lock.lock() {
                    guard.has_video = false;
                    status.store(guard.compute_status() as u8, Ordering::Release);
                }
            } else {
                video_needs_load = false;
            }
        }

        let Some(p) = pipeline.as_mut() else {
            continue;
        };

        p.ensure_playing();

        let frame_start = Instant::now();
        if let Err(err) = p.tick_and_render() {
            debug_log(&format!("GPU pipeline error ({err}); recovering"));
            pipeline = None;
            video_needs_load = active_video.is_some();
            thread::sleep(Duration::from_millis(250));
            continue;
        }

        let target_interval = Duration::from_nanos(1_000_000_000 / u64::from(fps_cap.max(1)));
        let elapsed = frame_start.elapsed();
        if let Some(remaining) = target_interval.checked_sub(elapsed)
            && let Ok(guard) = lock.lock()
        {
            let _ = cvar.wait_timeout(guard, remaining);
        }
    }

    drop(pipeline);
}

#[cfg(test)]
mod tests {
    use super::compute_cover_crop;

    #[test]
    fn cover_crop_16_9_on_16_9_is_full_frame() {
        let crop = compute_cover_crop(Some((3840, 2160)), 1920, 1080);
        assert_eq!(crop.left, 0.0);
        assert_eq!(crop.top, 0.0);
        assert_eq!(crop.right, 1.0);
        assert_eq!(crop.bottom, 1.0);
    }

    #[test]
    fn cover_crop_ultrawide_crops_horizontally() {
        let crop = compute_cover_crop(Some((2560, 1080)), 1920, 1080);
        assert!(crop.left > 0.1 && crop.right < 0.9);
        assert_eq!(crop.top, 0.0);
        assert_eq!(crop.bottom, 1.0);
    }
}
