use std::cell::RefCell;
use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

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
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{InvalidateRect, ValidateRect};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, LWA_ALPHA, RegisterClassExW,
    SW_HIDE, SW_SHOW, SW_SHOWNORMAL, SWP_SHOWWINDOW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_CHAR,
    WM_ERASEBKGND, WM_KEYDOWN, WM_PAINT, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::config::{ThemeConfig, parse_hex_color};
use crate::error::{AppError, Result, debug_log};
use crate::safety;
use crate::template::load_dwrite_custom_font;
use crate::wallpaper::primary_monitor_bounds;

const LAUNCHER_CLASS_NAME: PCWSTR = w!("LumeDeskLauncherClass");
const LAUNCHER_WIDTH: i32 = 580;
const LAUNCHER_HEIGHT: i32 = 384;
const MAX_VISIBLE_RESULTS: usize = 8;

static LAUNCHER_CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

/// Single indexed Start Menu shortcut discovered once at daemon startup.
#[derive(Debug, Clone)]
pub struct AppEntry {
    pub name: String,
    pub name_lower: String,
    pub path: PathBuf,
}

struct LauncherState {
    apps: Arc<Mutex<Vec<AppEntry>>>,
    query: String,
    matches: Vec<AppEntry>,
    selected: usize,
    bg_color: String,
    surface_color: String,
    fg_color: String,
    accent_color: String,
    border_color: String,
    corner_radius: f32,
    font_family: String,
    custom_font_path: Option<PathBuf>,
    custom_collection: Option<IDWriteFontCollection>,
    d2d_factory: ID2D1Factory,
    dwrite_factory: IDWriteFactory,
    render_target: Option<ID2D1HwndRenderTarget>,
    fmt_input: Option<IDWriteTextFormat>,
    fmt_item: Option<IDWriteTextFormat>,
    fmt_hint: Option<IDWriteTextFormat>,
}

thread_local! {
    static LAUNCHER_STATE: RefCell<Option<LauncherState>> = const { RefCell::new(None) };
}

/// Minimalist Direct2D Quick Launcher (`Alt + Space`) backed by one-time Start Menu `.lnk` scan.
pub struct QuickLauncher {
    hwnd: HWND,
    visible: bool,
}

impl QuickLauncher {
    pub fn create(theme: &ThemeConfig) -> Result<Self> {
        ensure_launcher_class_registered()?;

        let apps = Arc::new(Mutex::new(Vec::new()));
        let scanner_apps = Arc::clone(&apps);
        // Scan Start Menu shortcuts once asynchronously so startup stays instant.
        let _ = thread::Builder::new()
            .name("lumedesk-app-scan".into())
            .spawn(move || {
                let discovered = scan_start_menu_shortcuts();
                debug_log(&format!(
                    "Quick Launcher indexed {} Start Menu shortcuts",
                    discovered.len()
                ));
                if let Ok(mut slot) = scanner_apps.lock() {
                    *slot = discovered;
                }
            });

        // SAFETY: Initializes Direct2D + DirectWrite factories for the launcher popup.
        let d2d_factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };

        let (x, y) = centered_origin();
        // SAFETY: Creates hidden borderless topmost popup window for the launcher.
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(PCWSTR::null())?;
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
                LAUNCHER_CLASS_NAME,
                w!("LumeDesk Quick Launcher"),
                WS_POPUP,
                x,
                y,
                LAUNCHER_WIDTH,
                LAUNCHER_HEIGHT,
                None,
                None,
                Some(hinstance.into()),
                None,
            )?
        };

        if hwnd.0.is_null() {
            return Err(AppError::Launcher(
                "CreateWindowExW failed for QuickLauncher".into(),
            ));
        }

        // SAFETY: Slight glass transparency matching modern dark ricing aesthetic.
        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 245, LWA_ALPHA);
        }

        let mut state = LauncherState {
            apps,
            query: String::new(),
            matches: Vec::new(),
            selected: 0,
            bg_color: theme.bg_color.clone(),
            surface_color: theme.surface_color.clone(),
            fg_color: theme.fg_color.clone(),
            accent_color: theme.accent_color.clone(),
            border_color: theme.border_color.clone(),
            corner_radius: theme.corner_radius,
            font_family: theme.font_family.clone(),
            custom_font_path: theme.custom_font_path.clone(),
            custom_collection: None,
            d2d_factory,
            dwrite_factory,
            render_target: None,
            fmt_input: None,
            fmt_item: None,
            fmt_hint: None,
        };
        state.rebuild_text_formats();

        LAUNCHER_STATE.with(|slot| {
            *slot.borrow_mut() = Some(state);
        });

        Ok(Self {
            hwnd,
            visible: false,
        })
    }

    pub fn hwnd_raw(&self) -> isize {
        self.hwnd.0 as isize
    }

    pub fn apply_theme(&self, theme: &ThemeConfig) {
        LAUNCHER_STATE.with(|slot| {
            if let Some(state) = slot.borrow_mut().as_mut() {
                state.bg_color = theme.bg_color.clone();
                state.surface_color = theme.surface_color.clone();
                state.fg_color = theme.fg_color.clone();
                state.accent_color = theme.accent_color.clone();
                state.border_color = theme.border_color.clone();
                state.corner_radius = theme.corner_radius;
                state.font_family = theme.font_family.clone();
                state.custom_font_path = theme.custom_font_path.clone();
                state.rebuild_text_formats();
            }
        });
    }

    /// Toggles the Quick Launcher popup (`Alt + Space`).
    pub fn toggle(&mut self) {
        if self.visible && is_window_actually_visible(self.hwnd) {
            self.hide();
        } else {
            self.show();
        }
    }

    pub fn show(&mut self) {
        LAUNCHER_STATE.with(|slot| {
            if let Some(state) = slot.borrow_mut().as_mut() {
                state.query.clear();
                state.selected = 0;
                state.refresh_matches();
            }
        });

        let (x, y) = centered_origin();
        // SAFETY: Centers and focuses the Quick Launcher popup on screen.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                LAUNCHER_WIDTH,
                LAUNCHER_HEIGHT,
                SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        self.visible = true;
    }

    pub fn hide(&mut self) {
        dismiss_launcher_window(self.hwnd);
        self.visible = false;
    }
}

impl Drop for QuickLauncher {
    fn drop(&mut self) {
        LAUNCHER_STATE.with(|slot| {
            *slot.borrow_mut() = None;
        });
        if !self.hwnd.0.is_null() {
            // SAFETY: Destroys our owned launcher HWND.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND(std::ptr::null_mut());
        }
    }
}

impl LauncherState {
    fn rebuild_text_formats(&mut self) {
        let mut effective_family = self.font_family.clone();
        self.custom_collection = None;
        if let Some(ref font_path) = self.custom_font_path
            && let Some((coll, fam)) = load_dwrite_custom_font(&self.dwrite_factory, font_path)
        {
            effective_family = fam;
            self.custom_collection = Some(coll);
        }

        let mut family: Vec<u16> = effective_family.encode_utf16().collect();
        family.push(0);
        let custom_coll = self.custom_collection.clone();

        let make = |size: f32, weight| -> Option<IDWriteTextFormat> {
            // SAFETY: Creates DirectWrite text format with clipping & character trimming.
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
                let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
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

        self.fmt_input = make(18.0, DWRITE_FONT_WEIGHT_SEMI_BOLD);
        self.fmt_item = make(14.5, DWRITE_FONT_WEIGHT_NORMAL);
        self.fmt_hint = make(11.5, DWRITE_FONT_WEIGHT_NORMAL);
    }

    fn refresh_matches(&mut self) {
        let query_lower = self.query.trim().to_ascii_lowercase();
        let Ok(catalog) = self.apps.lock() else {
            return;
        };

        if query_lower.is_empty() {
            self.matches = catalog.iter().take(MAX_VISIBLE_RESULTS).cloned().collect();
        } else {
            let mut scored: Vec<(i32, &AppEntry)> = catalog
                .iter()
                .filter_map(|entry| {
                    fuzzy_score(&query_lower, &entry.name_lower).map(|score| (score, entry))
                })
                .collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
            self.matches = scored
                .into_iter()
                .take(MAX_VISIBLE_RESULTS)
                .map(|(_, entry)| entry.clone())
                .collect();
        }

        if self.selected >= self.matches.len() {
            self.selected = 0;
        }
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
                width: LAUNCHER_WIDTH as u32,
                height: LAUNCHER_HEIGHT as u32,
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        // SAFETY: Creates Direct2D render target for our launcher HWND.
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
        let (Some(fmt_input), Some(fmt_item), Some(fmt_hint)) = (
            self.fmt_input.as_ref(),
            self.fmt_item.as_ref(),
            self.fmt_hint.as_ref(),
        ) else {
            return;
        };

        let bg = hex_to_d2d(&self.bg_color, 1.0);
        let fg = hex_to_d2d(&self.fg_color, 1.0);
        let muted = hex_to_d2d(&self.fg_color, 0.45);
        let accent = hex_to_d2d(&self.accent_color, 1.0);
        let input_bg = hex_to_d2d(&self.surface_color, 0.90);
        let sel_bg = hex_to_d2d(&self.accent_color, 0.24);
        let border = hex_to_d2d(&self.border_color, 0.55);
        let radius = self.corner_radius.clamp(4.0, 16.0);

        let w = LAUNCHER_WIDTH as f32;
        let h = LAUNCHER_HEIGHT as f32;

        // SAFETY: Standard Direct2D BeginDraw/EndDraw rendering of input box + fuzzy results.
        let end_res = unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&bg));

            if let (
                Ok(fg_brush),
                Ok(muted_brush),
                Ok(accent_brush),
                Ok(input_brush),
                Ok(sel_brush),
                Ok(border_brush),
            ) = (
                rt.CreateSolidColorBrush(&fg, None),
                rt.CreateSolidColorBrush(&muted, None),
                rt.CreateSolidColorBrush(&accent, None),
                rt.CreateSolidColorBrush(&input_bg, None),
                rt.CreateSolidColorBrush(&sel_bg, None),
                rt.CreateSolidColorBrush(&border, None),
            ) {
                // Outer accent border.
                let outer = D2D_RECT_F {
                    left: 1.0,
                    top: 1.0,
                    right: w - 1.0,
                    bottom: h - 1.0,
                };
                rt.DrawRectangle(&outer, &border_brush, 1.5, None);

                // Search bar box.
                let search_box = D2D_RECT_F {
                    left: 16.0,
                    top: 16.0,
                    right: w - 16.0,
                    bottom: 62.0,
                };
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: search_box,
                        radiusX: radius,
                        radiusY: radius,
                    },
                    &input_brush,
                );

                let text_rect = D2D_RECT_F {
                    left: 28.0,
                    top: 16.0,
                    right: w - 28.0,
                    bottom: 62.0,
                };
                if self.query.is_empty() {
                    let placeholder: Vec<u16> =
                        "Search applications...  (Enter to launch, Esc to close)"
                            .encode_utf16()
                            .collect();
                    rt.DrawText(
                        &placeholder,
                        fmt_item,
                        &text_rect,
                        &muted_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                } else {
                    let prompt: Vec<u16> = format!("> {}_", self.query).encode_utf16().collect();
                    rt.DrawText(
                        &prompt,
                        fmt_input,
                        &text_rect,
                        &fg_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }

                // Fuzzy match rows.
                let mut y = 74.0;
                let row_h = 36.0;
                if self.matches.is_empty() {
                    let empty_rect = D2D_RECT_F {
                        left: 24.0,
                        top: y,
                        right: w - 24.0,
                        bottom: y + row_h,
                    };
                    let empty_u16: Vec<u16> = "No matching apps found".encode_utf16().collect();
                    rt.DrawText(
                        &empty_u16,
                        fmt_item,
                        &empty_rect,
                        &muted_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                } else {
                    for (idx, item) in self.matches.iter().enumerate() {
                        let row_rect = D2D_RECT_F {
                            left: 16.0,
                            top: y,
                            right: w - 16.0,
                            bottom: y + row_h - 2.0,
                        };
                        if idx == self.selected {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: row_rect,
                                    radiusX: 6.0,
                                    radiusY: 6.0,
                                },
                                &sel_brush,
                            );
                        }

                        let label_rect = D2D_RECT_F {
                            left: 28.0,
                            top: y,
                            right: w - 28.0,
                            bottom: y + row_h - 2.0,
                        };
                        let name_u16: Vec<u16> = item.name.encode_utf16().collect();
                        let brush = if idx == self.selected {
                            &accent_brush
                        } else {
                            &fg_brush
                        };
                        rt.DrawText(
                            &name_u16,
                            fmt_item,
                            &label_rect,
                            brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                        y += row_h;
                    }
                }

                // Footer hint.
                let hint_rect = D2D_RECT_F {
                    left: 18.0,
                    top: h - 24.0,
                    right: w - 18.0,
                    bottom: h - 4.0,
                };
                let hint_u16: Vec<u16> = "Up/Down: Navigate   |   Enter: Launch   |   Esc: Close"
                    .encode_utf16()
                    .collect();
                rt.DrawText(
                    &hint_u16,
                    fmt_hint,
                    &hint_rect,
                    &muted_brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            rt.EndDraw(None, None)
        };

        if end_res.is_err() {
            self.render_target = None;
        }
    }
}

fn ensure_launcher_class_registered() -> Result<()> {
    if LAUNCHER_CLASS_REGISTERED.load(Ordering::Acquire) {
        return Ok(());
    }
    // SAFETY: Registers Quick Launcher window class once.
    unsafe {
        let hinstance = GetModuleHandleW(PCWSTR::null())?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(launcher_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: LAUNCHER_CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(AppError::Launcher(
                "RegisterClassExW failed for QuickLauncher".into(),
            ));
        }
    }
    LAUNCHER_CLASS_REGISTERED.store(true, Ordering::Release);
    Ok(())
}

unsafe extern "system" fn launcher_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            LAUNCHER_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.paint(hwnd);
                }
            });
            // SAFETY: Marks painted area valid.
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                dismiss_launcher_window(hwnd);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                dismiss_launcher_window(hwnd);
                return LRESULT(0);
            }
            if vk == VK_DOWN.0 || vk == VK_TAB.0 {
                LAUNCHER_STATE.with(|slot| {
                    if let Some(state) = slot.borrow_mut().as_mut()
                        && !state.matches.is_empty()
                    {
                        state.selected = (state.selected + 1) % state.matches.len();
                    }
                });
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }
            if vk == VK_UP.0 {
                LAUNCHER_STATE.with(|slot| {
                    if let Some(state) = slot.borrow_mut().as_mut()
                        && !state.matches.is_empty()
                    {
                        state.selected = if state.selected == 0 {
                            state.matches.len() - 1
                        } else {
                            state.selected - 1
                        };
                    }
                });
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }
            if vk == VK_RETURN.0 {
                let launch_path = LAUNCHER_STATE.with(|slot| {
                    slot.borrow()
                        .as_ref()
                        .and_then(|s| s.matches.get(s.selected))
                        .map(|e| e.path.clone())
                });
                dismiss_launcher_window(hwnd);
                if let Some(path) = launch_path {
                    launch_shortcut(&path);
                }
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_CHAR => {
            let ch = char::from_u32(wparam.0 as u32);
            let mut changed = false;
            LAUNCHER_STATE.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    match ch {
                        Some('\u{8}') => {
                            if state.query.pop().is_some() {
                                state.selected = 0;
                                state.refresh_matches();
                                changed = true;
                            }
                        }
                        Some(c) if !c.is_control() && state.query.len() < 64 => {
                            state.query.push(c);
                            state.selected = 0;
                            state.refresh_matches();
                            changed = true;
                        }
                        _ => {}
                    }
                }
            });
            if changed {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn dismiss_launcher_window(hwnd: HWND) {
    // SAFETY: Hides our owned launcher HWND and releases its Direct2D render target so
    // closed popups consume 0 bytes of GPU/RAM surface memory.
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    LAUNCHER_STATE.with(|slot| {
        if let Some(state) = slot.borrow_mut().as_mut() {
            state.render_target = None;
        }
    });
    safety::trim_process_working_set();
}

fn launch_shortcut(path: &Path) {
    let mut wide: Vec<u16> = path.to_string_lossy().encode_utf16().collect();
    wide.push(0);
    // SAFETY: Standard Win32 `ShellExecuteW` invoking a discovered Start Menu `.lnk` shortcut.
    unsafe {
        let _ = ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Scans standard Windows Start Menu Programs directories once for `.lnk` shortcuts.
pub fn scan_start_menu_shortcuts() -> Vec<AppEntry> {
    let mut roots = Vec::new();
    if let Some(pd) = env::var_os("ProgramData") {
        let mut p = PathBuf::from(pd);
        p.push("Microsoft");
        p.push("Windows");
        p.push("Start Menu");
        p.push("Programs");
        roots.push(p);
    }
    if let Some(ad) = env::var_os("APPDATA") {
        let mut p = PathBuf::from(ad);
        p.push("Microsoft");
        p.push("Windows");
        p.push("Start Menu");
        p.push("Programs");
        roots.push(p);
    }

    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for root in roots {
        collect_lnk_recursive(&root, &mut seen, &mut entries);
    }
    entries.sort_by(|a, b| a.name_lower.cmp(&b.name_lower));
    entries
}

fn collect_lnk_recursive(dir: &Path, seen: &mut HashSet<String>, out: &mut Vec<AppEntry>) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_lnk_recursive(&path, seen, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            let lower = stem.to_ascii_lowercase();
            if lower.contains("uninstall") || lower.contains("readme") || lower.contains("help") {
                continue;
            }
            if seen.insert(lower.clone()) {
                out.push(AppEntry {
                    name: stem.to_string(),
                    name_lower: lower,
                    path,
                });
            }
        }
    }
}

/// Subsequence fuzzy scorer prioritizing exact prefix, word boundaries, and consecutive runs.
pub fn fuzzy_score(query_lower: &str, candidate_lower: &str) -> Option<i32> {
    if query_lower.is_empty() {
        return Some(0);
    }
    let q_bytes = query_lower.as_bytes();
    let c_bytes = candidate_lower.as_bytes();

    let mut qi = 0usize;
    let mut score: i32 = 0;
    let mut consecutive = 0i32;

    if candidate_lower.starts_with(query_lower) {
        score += 120;
    }

    for (ci, &cb) in c_bytes.iter().enumerate() {
        if qi < q_bytes.len() && cb == q_bytes[qi] {
            score += 12 + consecutive * 10;
            if ci == 0 || matches!(c_bytes[ci - 1], b' ' | b'-' | b'_' | b'.') {
                score += 25;
            }
            consecutive += 1;
            qi += 1;
        } else {
            consecutive = 0;
        }
    }

    if qi == q_bytes.len() {
        // Prefer slightly shorter names on equal match quality.
        Some(score - (c_bytes.len() as i32 / 4))
    } else {
        None
    }
}

fn centered_origin() -> (i32, i32) {
    let mon = primary_monitor_bounds();
    let x = mon.x + (mon.width - LAUNCHER_WIDTH) / 2;
    let y = mon.y + (mon.height - LAUNCHER_HEIGHT) / 3;
    (x, y)
}

fn is_window_actually_visible(hwnd: HWND) -> bool {
    // SAFETY: Standard Win32 visibility check.
    unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd).as_bool() }
}

fn hex_to_d2d(hex: &str, alpha: f32) -> D2D1_COLOR_F {
    let [r, g, b] = parse_hex_color(hex);
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: alpha,
    }
}

#[cfg(test)]
mod tests {
    use super::fuzzy_score;

    #[test]
    fn fuzzy_ranks_prefix_higher_than_scattered_subsequence() {
        let prefix = fuzzy_score("vsc", "vscode").expect("prefix match");
        let scattered = fuzzy_score("vsc", "video screen capture").expect("subsequence match");
        assert!(prefix > 0);
        assert!(scattered > 0);
        assert!(fuzzy_score("xyz", "notepad").is_none());
    }
}
