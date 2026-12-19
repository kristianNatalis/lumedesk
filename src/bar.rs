use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use sysinfo::System;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection,
    IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{InvalidateRect, ValidateRect};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::{
    ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABN_POSCHANGED, APPBARDATA,
    SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, KillTimer, LWA_ALPHA,
    LWA_COLORKEY, PostMessageW, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetTimer, SetWindowPos,
    ShowWindow, WM_APP, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_PAINT, WM_TIMER, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::config::{BarConfig, BarStyle, parse_hex_color};
use crate::error::{AppError, Result, debug_log};
use crate::safety;
use crate::template::load_dwrite_custom_font;
use crate::wallpaper::{WM_APP_BAR_WORKSPACE_CLICK, WallpaperStatus, primary_monitor_bounds};
use crate::wm::WmBarSnapshot;

const TOP_BAR_CLASS_NAME: PCWSTR = w!("LumeDeskTopBarClass");
const WM_APPBAR_CALLBACK: u32 = WM_APP + 0x310;
const TIMER_STATS_ID: usize = 1;

/// Special colorkey RGB(1, 2, 3) used for crystal-clear transparent gaps around Floating Pills
/// and between 3 Segmented Islands (`COLORREF` is `0x00BBGGRR`).
const TRANSPARENT_KEY_COLORREF: COLORREF = COLORREF(0x0003_0201);
const TRANSPARENT_KEY_D2D: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 1.0 / 255.0,
    g: 2.0 / 255.0,
    b: 3.0 / 255.0,
    a: 1.0,
};

const WS_INNER_PAD_X: f32 = 10.0;
const WS_PILL_W: f32 = 25.0;
const WS_PILL_GAP: f32 = 4.0;

static BAR_CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

struct BarDrawState {
    config: BarConfig,
    event_bridge_hwnd: isize,
    width: u32,
    height: u32,
    wm: WmBarSnapshot,
    wallpaper_status: WallpaperStatus,
    cpu_pct: f32,
    ram_pct: f32,
    battery: Option<(u8, bool)>,
    clock_text: String,
    hidden_for_fullscreen: bool,
    sys: Option<System>,
    d2d_factory: ID2D1Factory,
    dwrite_factory: IDWriteFactory,
    custom_collection: Option<IDWriteFontCollection>,
    render_target: Option<ID2D1HwndRenderTarget>,
    fmt_left: Option<IDWriteTextFormat>,
    fmt_center: Option<IDWriteTextFormat>,
    fmt_right: Option<IDWriteTextFormat>,
    fmt_bold_center: Option<IDWriteTextFormat>,
}

thread_local! {
    static BAR_STATE: RefCell<Option<BarDrawState>> = const { RefCell::new(None) };
}

/// Native Direct2D + DirectWrite Top Status Bar supporting Docked, Floating Pill, and 3-Island UI Templates.
pub struct TopBar {
    hwnd: HWND,
    appbar_registered: bool,
    enabled: bool,
    hidden_for_fullscreen: bool,
}

impl TopBar {
    pub fn create(
        config: BarConfig,
        event_bridge_hwnd: isize,
        wm: WmBarSnapshot,
        wallpaper_status: WallpaperStatus,
    ) -> Result<Self> {
        ensure_bar_class_registered()?;

        // SAFETY: Initializes Direct2D & DirectWrite factories on the UI thread.
        let d2d_factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };

        let mon = primary_monitor_bounds();
        let width = mon.width.max(320) as u32;
        let total_h = effective_window_height(&config) as u32;

        // SAFETY: Creates borderless topmost layered window for the Top Status Bar.
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(PCWSTR::null())?;
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                TOP_BAR_CLASS_NAME,
                w!("LumeDesk Top Bar"),
                WS_POPUP,
                mon.x,
                mon.y,
                width as i32,
                total_h as i32,
                None,
                None,
                Some(hinstance.into()),
                None,
            )?
        };

        if hwnd.0.is_null() {
            return Err(AppError::Bar("CreateWindowExW failed for TopBar".into()));
        }

        apply_window_layering(hwnd, &config);

        let (sys, cpu_pct, ram_pct) = if config.enabled {
            let mut s = System::new()
                .map_err(|err| AppError::Bar(format!("sysinfo init failed: {err}")))?;
            s.refresh_cpu_usage();
            s.refresh_memory();
            let (c, r) = read_sys_usage(&s);
            (Some(s), c, r)
        } else {
            (None, 0.0, 0.0)
        };

        let mut draw_state = BarDrawState {
            config: config.clone(),
            event_bridge_hwnd,
            width,
            height: total_h,
            wm,
            wallpaper_status,
            cpu_pct,
            ram_pct,
            battery: query_battery_status(),
            clock_text: current_clock_hhmm(),
            hidden_for_fullscreen: false,
            sys,
            d2d_factory,
            dwrite_factory,
            custom_collection: None,
            render_target: None,
            fmt_left: None,
            fmt_center: None,
            fmt_right: None,
            fmt_bold_center: None,
        };
        draw_state.rebuild_text_formats();

        BAR_STATE.with(|slot| {
            *slot.borrow_mut() = Some(draw_state);
        });

        let mut bar = Self {
            hwnd,
            appbar_registered: false,
            enabled: config.enabled,
            hidden_for_fullscreen: false,
        };

        if config.enabled {
            bar.dock_appbar(&config);
            bar.start_timer(config.update_interval_secs);
            bar.show_bar();
        }

        debug_log(&format!(
            "TopBar initialized (enabled={}, style={:?}, template='{}')",
            config.enabled, config.style, config.template_name
        ));

        Ok(bar)
    }

    pub fn hwnd_raw(&self) -> isize {
        self.hwnd.0 as isize
    }

    pub fn update_state(&self, wm: WmBarSnapshot, wallpaper_status: WallpaperStatus) {
        BAR_STATE.with(|slot| {
            if let Some(state) = slot.borrow_mut().as_mut() {
                state.wm = wm;
                state.wallpaper_status = wallpaper_status;
            }
        });
        if self.enabled && !self.hidden_for_fullscreen {
            self.request_redraw();
        }
    }

    pub fn set_fullscreen_hidden(&mut self, hidden: bool) {
        if self.hidden_for_fullscreen == hidden {
            return;
        }
        self.hidden_for_fullscreen = hidden;
        BAR_STATE.with(|slot| {
            if let Some(state) = slot.borrow_mut().as_mut() {
                state.hidden_for_fullscreen = hidden;
            }
        });

        if !self.enabled {
            return;
        }

        // SAFETY: Hides/shows our owned Top Bar HWND when fullscreen games launch or exit.
        unsafe {
            if hidden {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            } else {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE,
                );
                self.request_redraw();
            }
        }
    }

    pub fn apply_config(&mut self, config: BarConfig) {
        let was_enabled = self.enabled;
        self.enabled = config.enabled;

        apply_window_layering(self.hwnd, &config);

        let total_h = effective_window_height(&config) as u32;
        BAR_STATE.with(|slot| {
            if let Some(state) = slot.borrow_mut().as_mut() {
                state.config = config.clone();
                state.height = total_h;
                state.rebuild_text_formats();
                state.render_target = None;
                if config.enabled {
                    if state.sys.is_none()
                        && let Ok(mut s) = System::new()
                    {
                        s.refresh_cpu_usage();
                        s.refresh_memory();
                        let (c, r) = read_sys_usage(&s);
                        state.cpu_pct = c;
                        state.ram_pct = r;
                        state.sys = Some(s);
                    }
                } else {
                    state.sys = None;
                }
            }
        });

        if config.enabled {
            self.dock_appbar(&config);
            self.start_timer(config.update_interval_secs);
            if !self.hidden_for_fullscreen {
                self.show_bar();
            }
            self.request_redraw();
        } else if was_enabled {
            self.stop_timer();
            self.undock_appbar();
            // SAFETY: Hides Top Bar when disabled in settings.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub fn handle_display_change(&mut self) {
        if self.enabled {
            let cfg = BAR_STATE.with(|slot| slot.borrow().as_ref().map(|s| s.config.clone()));
            if let Some(cfg) = cfg {
                self.dock_appbar(&cfg);
                self.request_redraw();
            }
        }
    }

    fn dock_appbar(&mut self, cfg: &BarConfig) {
        let mon = primary_monitor_bounds();
        let h = effective_window_height(cfg);

        let mut abd = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uCallbackMessage: WM_APPBAR_CALLBACK,
            uEdge: ABE_TOP,
            rc: windows::Win32::Foundation::RECT {
                left: mon.x,
                top: mon.y,
                right: mon.x + mon.width,
                bottom: mon.y + h,
            },
            ..Default::default()
        };

        // SAFETY: Standard Windows Shell AppBar registration & edge positioning.
        unsafe {
            if !self.appbar_registered {
                let _ = SHAppBarMessage(ABM_NEW, &mut abd);
                self.appbar_registered = true;
                safety::register_appbar_hwnd(self.hwnd);
            }
            let _ = SHAppBarMessage(ABM_QUERYPOS, &mut abd);
            abd.rc.bottom = abd.rc.top + h;
            let _ = SHAppBarMessage(ABM_SETPOS, &mut abd);

            let w = (abd.rc.right - abd.rc.left).max(320);
            let final_h = (abd.rc.bottom - abd.rc.top).max(22);

            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                abd.rc.left,
                abd.rc.top,
                w,
                final_h,
                SWP_NOACTIVATE,
            );

            BAR_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.width = w as u32;
                    state.height = final_h as u32;
                    if let Some(ref rt) = state.render_target {
                        let _ = rt.Resize(&D2D_SIZE_U {
                            width: state.width,
                            height: state.height,
                        });
                    }
                }
            });
        }
    }

    fn undock_appbar(&mut self) {
        if !self.appbar_registered {
            return;
        }
        let mut abd = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            ..Default::default()
        };
        // SAFETY: Releases reserved top-edge desktop work area.
        unsafe {
            let _ = SHAppBarMessage(ABM_REMOVE, &mut abd);
        }
        self.appbar_registered = false;
        safety::clear_appbar_hwnd();
    }

    fn show_bar(&self) {
        // SAFETY: Shows Top Bar without stealing focus from active user applications.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.request_redraw();
    }

    fn start_timer(&self, interval_secs: u64) {
        let ms = (interval_secs.clamp(1, 30) * 1000) as u32;
        // SAFETY: Registers periodic stats refresh timer on our owned Top Bar HWND.
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_STATS_ID, ms, None);
        }
    }

    fn stop_timer(&self) {
        // SAFETY: Stops periodic stats timer.
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_STATS_ID);
        }
    }

    fn request_redraw(&self) {
        // SAFETY: Marks Top Bar client area dirty to trigger Direct2D `WM_PAINT`.
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }
}

impl Drop for TopBar {
    fn drop(&mut self) {
        self.stop_timer();
        self.undock_appbar();
        BAR_STATE.with(|slot| {
            *slot.borrow_mut() = None;
        });
        if !self.hwnd.0.is_null() {
            // SAFETY: Destroys our owned Top Bar HWND.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND(std::ptr::null_mut());
        }
    }
}

fn effective_window_height(cfg: &BarConfig) -> i32 {
    let base = cfg.height.clamp(22, 64);
    match cfg.style {
        BarStyle::DockedFull => base,
        BarStyle::FloatingPill | BarStyle::SegmentedIslands => {
            base + cfg.margin_top.clamp(0, 32)
        }
    }
}

fn apply_window_layering(hwnd: HWND, cfg: &BarConfig) {
    // SAFETY: Configures translucent opacity, plus colorkey transparency for floating/island bars.
    unsafe {
        match cfg.style {
            BarStyle::DockedFull => {
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), cfg.opacity, LWA_ALPHA);
            }
            BarStyle::FloatingPill | BarStyle::SegmentedIslands => {
                let _ = SetLayeredWindowAttributes(
                    hwnd,
                    TRANSPARENT_KEY_COLORREF,
                    cfg.opacity,
                    LWA_COLORKEY | LWA_ALPHA,
                );
            }
        }
    }
}

impl BarDrawState {
    fn rebuild_text_formats(&mut self) {
        // Load custom Google Font `.ttf`/`.otf` into an isolated DirectWrite collection if configured.
        let mut effective_family = self.config.font_family.clone();
        self.custom_collection = None;
        if let Some(ref font_path) = self.config.custom_font_path
            && let Some((collection, detected_family)) =
                load_dwrite_custom_font(&self.dwrite_factory, font_path)
        {
            effective_family = detected_family;
            self.custom_collection = Some(collection);
        }

        let mut family: Vec<u16> = effective_family.encode_utf16().collect();
        family.push(0);
        let size = self.config.font_size.clamp(9.0, 24.0);
        let custom_coll = self.custom_collection.clone();

        let make = |weight, align| -> Option<IDWriteTextFormat> {
            // SAFETY: Creates DirectWrite text format (falling back to system font if custom fails).
            unsafe {
                let fmt = self
                    .dwrite_factory
                    .CreateTextFormat(
                        PCWSTR(family.as_ptr()),
                        custom_coll.as_ref(),
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        w!("en-us"),
                    )
                    .or_else(|_| {
                        self.dwrite_factory.CreateTextFormat(
                            w!("Segoe UI"),
                            None,
                            weight,
                            DWRITE_FONT_STYLE_NORMAL,
                            DWRITE_FONT_STRETCH_NORMAL,
                            size,
                            w!("en-us"),
                        )
                    })
                    .ok()?;
                let _ = fmt.SetTextAlignment(align);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                let _ = fmt.SetTrimming(&trimming, None);
                Some(fmt)
            }
        };

        self.fmt_left = make(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING);
        self.fmt_center = make(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER);
        self.fmt_right = make(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING);
        self.fmt_bold_center = make(DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER);
    }

    fn ensure_render_target(&mut self, hwnd: HWND) -> Option<ID2D1HwndRenderTarget> {
        if let Some(ref rt) = self.render_target {
            return Some(rt.clone());
        }

        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            ..Default::default()
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U {
                width: self.width.max(1),
                height: self.height.max(1),
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };

        // SAFETY: Creates Direct2D HWND render target bound to our Top Bar window.
        let rt = unsafe {
            self.d2d_factory
                .CreateHwndRenderTarget(&rt_props, &hwnd_props)
                .ok()?
        };
        self.render_target = Some(rt.clone());
        Some(rt)
    }

    fn paint(&mut self, hwnd: HWND) {
        let Some(rt) = self.ensure_render_target(hwnd) else {
            return;
        };
        let (Some(fmt_center), Some(fmt_right), Some(fmt_bold)) = (
            self.fmt_center.as_ref(),
            self.fmt_right.as_ref(),
            self.fmt_bold_center.as_ref(),
        ) else {
            return;
        };

        let bg = safe_hex_to_d2d(&self.config.bg_color, 1.0);
        let surface = safe_hex_to_d2d(&self.config.surface_color, 1.0);
        let fg = safe_hex_to_d2d(&self.config.fg_color, 1.0);
        let muted_fg = safe_hex_to_d2d(&self.config.fg_color, 0.45);
        let accent = safe_hex_to_d2d(&self.config.accent_color, 1.0);
        let active_ws = safe_hex_to_d2d(&self.config.active_ws_color, 1.0);
        let border_col = safe_hex_to_d2d(&self.config.border_color, 0.50);
        let badge_bg = safe_hex_to_d2d(&self.config.accent_color, 0.18);

        let w = self.width as f32;
        let win_h = self.height as f32;
        let style = self.config.style;
        let margin_x = if style == BarStyle::DockedFull {
            0.0
        } else {
            self.config.margin_x.clamp(0, 80) as f32
        };
        let top_y = if style == BarStyle::DockedFull {
            0.0
        } else {
            self.config.margin_top.clamp(0, 32) as f32
        };
        let bar_h = (win_h - top_y).max(20.0);
        let bottom_y = top_y + bar_h;
        let radius = if style == BarStyle::DockedFull {
            0.0
        } else {
            self.config.corner_radius.clamp(0.0, bar_h * 0.5)
        };
        let pill_radius = (radius * 0.65).clamp(4.0, 10.0);
        let border_w = self.config.border_width.clamp(0.0, 4.0);

        let pill_top = top_y + 4.0_f32.min(bar_h * 0.15);
        let pill_bottom = (bottom_y - 4.0_f32.min(bar_h * 0.15)).max(pill_top + 10.0);

        // Calculate module geometry ahead of drawing so SegmentedIslands can wrap each group cleanly.
        let ws_block_start = margin_x + WS_INNER_PAD_X;
        let ws_total_w = 9.0 * WS_PILL_W + 8.0 * WS_PILL_GAP;
        let badge_left = ws_block_start + ws_total_w + 8.0;
        let badge_right = badge_left + 54.0;
        let left_island_right = badge_right + WS_INNER_PAD_X;

        let mut right_parts = Vec::with_capacity(5);
        right_parts.push(self.wallpaper_status.bar_label().to_string());
        right_parts.push(format!("CPU {:>2.0}%", self.cpu_pct.clamp(0.0, 100.0)));
        right_parts.push(format!("RAM {:>2.0}%", self.ram_pct.clamp(0.0, 100.0)));
        if let Some((pct, charging)) = self.battery {
            let suffix = if charging { "+" } else { "" };
            right_parts.push(format!("BAT {pct}%{suffix}"));
        }
        right_parts.push(self.clock_text.clone());
        let right_str = right_parts.join("  |  ");

        let right_content_w = ((right_str.len() as f32) * (self.config.font_size * 0.56) + 28.0)
            .clamp(240.0, (w * 0.44).max(240.0));
        let right_island_right = (w - margin_x).max(left_island_right + 40.0);
        let right_island_left = (right_island_right - right_content_w).max(left_island_right + 16.0);

        let center_avail_left = left_island_right + 14.0;
        let center_avail_right = (right_island_left - 14.0).max(center_avail_left);
        let center_w = ((self.wm.active_title.chars().count() as f32)
            * (self.config.font_size * 0.58)
            + 36.0)
            .clamp(140.0, (center_avail_right - center_avail_left).max(0.0));
        let center_mid = (center_avail_left + center_avail_right) * 0.5;
        let center_island_left = (center_mid - center_w * 0.5).max(center_avail_left);
        let center_island_right = (center_mid + center_w * 0.5).min(center_avail_right);

        // SAFETY: Standard Direct2D BeginDraw -> vector primitives & text -> EndDraw cycle.
        let end_res = unsafe {
            rt.BeginDraw();

            match style {
                BarStyle::DockedFull => rt.Clear(Some(&bg)),
                BarStyle::FloatingPill | BarStyle::SegmentedIslands => {
                    rt.Clear(Some(&TRANSPARENT_KEY_D2D));
                }
            }

            if let (
                Ok(bg_brush),
                Ok(surface_brush),
                Ok(fg_brush),
                Ok(muted_brush),
                Ok(accent_brush),
                Ok(active_brush),
                Ok(badge_brush),
                Ok(border_brush),
            ) = (
                rt.CreateSolidColorBrush(&bg, None),
                rt.CreateSolidColorBrush(&surface, None),
                rt.CreateSolidColorBrush(&fg, None),
                rt.CreateSolidColorBrush(&muted_fg, None),
                rt.CreateSolidColorBrush(&accent, None),
                rt.CreateSolidColorBrush(&active_ws, None),
                rt.CreateSolidColorBrush(&badge_bg, None),
                rt.CreateSolidColorBrush(&border_col, None),
            ) {
                // Draw container chrome depending on active UI Template `BarStyle`.
                match style {
                    BarStyle::DockedFull => {
                        if border_w > 0.0 {
                            let line_rect = D2D_RECT_F {
                                left: 0.0,
                                top: (bottom_y - border_w).max(0.0),
                                right: w,
                                bottom: bottom_y,
                            };
                            rt.FillRectangle(&line_rect, &border_brush);
                        }
                    }
                    BarStyle::FloatingPill => {
                        let pill = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: margin_x,
                                top: top_y + 0.5,
                                right: (w - margin_x).max(margin_x + 20.0),
                                bottom: bottom_y - 0.5,
                            },
                            radiusX: radius,
                            radiusY: radius,
                        };
                        rt.FillRoundedRectangle(&pill, &bg_brush);
                        if border_w > 0.0 {
                            rt.DrawRoundedRectangle(&pill, &border_brush, border_w, None);
                        }
                    }
                    BarStyle::SegmentedIslands => {
                        let draw_island = |left: f32, right: f32| {
                            if right <= left + 8.0 {
                                return;
                            }
                            let island = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left,
                                    top: top_y + 0.5,
                                    right,
                                    bottom: bottom_y - 0.5,
                                },
                                radiusX: radius,
                                radiusY: radius,
                            };
                            rt.FillRoundedRectangle(&island, &bg_brush);
                            if border_w > 0.0 {
                                rt.DrawRoundedRectangle(&island, &border_brush, border_w, None);
                            }
                        };

                        draw_island(margin_x, left_island_right);
                        if center_avail_right > center_avail_left + 60.0 {
                            draw_island(center_island_left, center_island_right);
                        }
                        draw_island(right_island_left, right_island_right);
                    }
                }

                // 1. Left group: Virtual Workspaces 1..=9 + Tiling Layout badge.
                let mut x = ws_block_start;
                for ws in 1usize..=9 {
                    let is_active = ws == self.wm.active_workspace;
                    let is_occupied = (self.wm.occupied_mask & (1 << (ws - 1))) != 0;
                    let rect = D2D_RECT_F {
                        left: x,
                        top: pill_top,
                        right: x + WS_PILL_W,
                        bottom: pill_bottom,
                    };
                    let rounded = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: pill_radius,
                        radiusY: pill_radius,
                    };

                    if is_active {
                        rt.FillRoundedRectangle(&rounded, &active_brush);
                    } else if is_occupied {
                        rt.FillRoundedRectangle(&rounded, &surface_brush);
                    }

                    let glyph = self
                        .config
                        .ws_style
                        .format_ws(ws, is_active, is_occupied);
                    let label: Vec<u16> = glyph.encode_utf16().collect();
                    let brush = if is_active || is_occupied {
                        &fg_brush
                    } else {
                        &muted_brush
                    };
                    let fmt = if is_active { fmt_bold } else { fmt_center };
                    rt.DrawText(
                        &label,
                        fmt,
                        &rect,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );

                    x += WS_PILL_W + WS_PILL_GAP;
                }

                let mode_text = if self.wm.tiling_enabled {
                    self.wm.layout.label()
                } else {
                    "FLOAT"
                };
                let badge_rect = D2D_RECT_F {
                    left: badge_left,
                    top: pill_top,
                    right: badge_right,
                    bottom: pill_bottom,
                };
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: badge_rect,
                        radiusX: pill_radius,
                        radiusY: pill_radius,
                    },
                    &badge_brush,
                );
                let mode_u16: Vec<u16> = mode_text.encode_utf16().collect();
                rt.DrawText(
                    &mode_u16,
                    fmt_bold,
                    &badge_rect,
                    &accent_brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );

                // 2. Right group: Wallpaper + CPU + RAM + Battery + Clock.
                let right_u16: Vec<u16> = right_str.encode_utf16().collect();
                let right_text_rect = D2D_RECT_F {
                    left: right_island_left + 10.0,
                    top: top_y,
                    right: right_island_right - 12.0,
                    bottom: bottom_y,
                };
                rt.DrawText(
                    &right_u16,
                    fmt_right,
                    &right_text_rect,
                    &fg_brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );

                // 3. Center group: Active Window Title.
                if center_avail_right > center_avail_left + 60.0 {
                    let (t_left, t_right) = if style == BarStyle::SegmentedIslands {
                        (center_island_left + 12.0, center_island_right - 12.0)
                    } else {
                        (center_avail_left, center_avail_right)
                    };
                    if t_right > t_left + 20.0 {
                        let title_rect = D2D_RECT_F {
                            left: t_left,
                            top: top_y,
                            right: t_right,
                            bottom: bottom_y,
                        };
                        let title_u16: Vec<u16> = self.wm.active_title.encode_utf16().collect();
                        rt.DrawText(
                            &title_u16,
                            fmt_center,
                            &title_rect,
                            &fg_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            }

            rt.EndDraw(None, None)
        };

        if end_res.is_err() {
            self.render_target = None;
        }
    }

    fn refresh_stats(&mut self) {
        if self.hidden_for_fullscreen {
            return;
        }
        if let Some(ref mut sys) = self.sys {
            sys.refresh_cpu_usage();
            sys.refresh_memory();
            let (cpu, ram) = read_sys_usage(sys);
            self.cpu_pct = cpu;
            self.ram_pct = ram;
        }
        self.battery = query_battery_status();
        self.clock_text = current_clock_hhmm();
    }
}

fn ensure_bar_class_registered() -> Result<()> {
    if BAR_CLASS_REGISTERED.load(Ordering::Acquire) {
        return Ok(());
    }
    // SAFETY: Registers Top Bar window class once.
    unsafe {
        let hinstance = GetModuleHandleW(PCWSTR::null())?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(bar_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: TOP_BAR_CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(AppError::Bar("RegisterClassExW failed for TopBar".into()));
        }
    }
    BAR_CLASS_REGISTERED.store(true, Ordering::Release);
    Ok(())
}

unsafe extern "system" fn bar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            BAR_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.paint(hwnd);
                }
            });
            // SAFETY: Marks painted client region valid after Direct2D presentation.
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_STATS_ID => {
            BAR_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.refresh_stats();
                }
            });
            // SAFETY: Triggers Direct2D redraw with fresh stats.
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let click_x = (lparam.0 & 0xFFFF) as i16 as f32;
            let (bridge, start_x) = BAR_STATE.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .map(|s| {
                        let mx = if s.config.style == BarStyle::DockedFull {
                            0.0
                        } else {
                            s.config.margin_x.clamp(0, 80) as f32
                        };
                        (s.event_bridge_hwnd, mx + WS_INNER_PAD_X)
                    })
                    .unwrap_or((0, WS_INNER_PAD_X))
            });
            if let Some(ws) = hit_test_workspace_pill(click_x, start_x)
                && bridge != 0
            {
                // SAFETY: Posts clicked workspace index (1..=9) to EventBridgeWindow.
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(bridge as *mut c_void)),
                        WM_APP_BAR_WORKSPACE_CLICK,
                        WPARAM(ws),
                        LPARAM(0),
                    );
                }
            }
            LRESULT(0)
        }
        WM_APPBAR_CALLBACK if wparam.0 as u32 == ABN_POSCHANGED => {
            // SAFETY: Non-activating redraw request.
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn hit_test_workspace_pill(x: f32, start_x: f32) -> Option<usize> {
    if x < start_x {
        return None;
    }
    let stride = WS_PILL_W + WS_PILL_GAP;
    let rel = x - start_x;
    let idx = (rel / stride).floor() as usize;
    let in_pill = (rel - idx as f32 * stride) <= WS_PILL_W;
    if idx < 9 && in_pill {
        Some(idx + 1)
    } else {
        None
    }
}

/// Converts `#RRGGBB` into Direct2D color while nudging exact `[1, 2, 3]` to `[1, 2, 4]`
/// so user colors never collide with the `LWA_COLORKEY` transparent background key.
fn safe_hex_to_d2d(hex: &str, alpha: f32) -> D2D1_COLOR_F {
    let mut rgb = parse_hex_color(hex);
    if rgb == [1, 2, 3] {
        rgb[2] = 4;
    }
    D2D1_COLOR_F {
        r: rgb[0] as f32 / 255.0,
        g: rgb[1] as f32 / 255.0,
        b: rgb[2] as f32 / 255.0,
        a: alpha,
    }
}

fn read_sys_usage(sys: &System) -> (f32, f32) {
    let cpu = sys.global_cpu_usage();
    let total = sys.total_memory();
    let ram = if total > 0 {
        (sys.used_memory() as f64 / total as f64 * 100.0) as f32
    } else {
        0.0
    };
    (cpu, ram)
}

fn query_battery_status() -> Option<(u8, bool)> {
    let mut sps = SYSTEM_POWER_STATUS::default();
    // SAFETY: Standard Win32 power query returning battery percentage & AC status.
    unsafe {
        if GetSystemPowerStatus(&mut sps).is_ok()
            && (sps.BatteryFlag & 128) == 0
            && sps.BatteryLifePercent <= 100
        {
            let charging = sps.ACLineStatus == 1 || (sps.BatteryFlag & 8) != 0;
            return Some((sps.BatteryLifePercent, charging));
        }
    }
    None
}

fn current_clock_hhmm() -> String {
    // SAFETY: `GetLocalTime` returns local wall-clock time without external timezone crates.
    let st = unsafe { GetLocalTime() };
    format!("{:02}:{:02}", st.wHour, st.wMinute)
}
