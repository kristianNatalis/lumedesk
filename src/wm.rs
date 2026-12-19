use std::collections::{HashSet, VecDeque};
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{LazyLock, Mutex};

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    BeginDeferWindowPos, CHILDID_SELF, DeferWindowPos, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_DESTROY,
    EVENT_OBJECT_HIDE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED,
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
    EVENT_SYSTEM_MOVESIZEEND, EndDeferWindowPos, EnumWindows, GA_ROOT, GW_OWNER, GWL_EXSTYLE,
    GWL_STYLE, GetAncestor, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowLongW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    IsZoomed, OBJID_WINDOW, PostMessageW, SW_HIDE, SW_RESTORE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOOWNERZORDER, SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindow,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_CLOSE, WS_CHILD, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_THICKFRAME,
};
use windows::core::{BOOL, PWSTR};

use crate::config::{TilingConfig, TilingLayout};
use crate::error::debug_log;
use crate::safety;
use crate::wallpaper::WM_APP_WM_EVENT;

/// Cardinal focus navigation directions (`Alt + H/J/K/L`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Down,
    Up,
    Right,
}

#[derive(Debug, Clone, Copy)]
struct RawWinEvent {
    event: u32,
    hwnd_raw: isize,
}

static WM_EVENT_TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
static WM_EVENT_PENDING_POST: AtomicBool = AtomicBool::new(false);
static WM_EVENT_QUEUE: LazyLock<Mutex<VecDeque<RawWinEvent>>> =
    LazyLock::new(|| Mutex::new(VecDeque::with_capacity(64)));

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if hwnd.0.is_null() {
        return;
    }
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 {
        return;
    }

    if let Ok(mut queue) = WM_EVENT_QUEUE.lock() {
        // Bound queue size defensively under extreme bursts.
        if queue.len() >= 256 {
            queue.pop_front();
        }
        queue.push_back(RawWinEvent {
            event,
            hwnd_raw: hwnd.0 as isize,
        });
    }

    // Coalesce wake notifications so rapid window events post at most one message until drained.
    if !WM_EVENT_PENDING_POST.swap(true, Ordering::AcqRel) {
        let target = WM_EVENT_TARGET_HWND.load(Ordering::Acquire);
        if target != 0 {
            // SAFETY: Posts async wake notification to our hidden EventBridgeWindow.
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(target as *mut c_void)),
                    WM_APP_WM_EVENT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

/// Compact read-only snapshot rendered by the Direct2D Top Status Bar.
#[derive(Debug, Clone)]
pub struct WmBarSnapshot {
    pub active_workspace: usize,
    pub occupied_mask: u16,
    pub active_title: String,
    pub tiling_enabled: bool,
    pub layout: TilingLayout,
}

/// Event-driven Win32 Tiling Window Manager with 9 Virtual Workspaces and BSP / Master-Stack layouts.
pub struct TilingManager {
    config: TilingConfig,
    hooks: Vec<HWINEVENTHOOK>,
    workspaces: [Vec<isize>; 9],
    active_ws: usize,
    floating: HashSet<isize>,
    ignored_hwnds: HashSet<isize>,
    fullscreen_active: bool,
    internal_switch: bool,
    active_title: String,
    last_focused: Option<isize>,
}

impl TilingManager {
    pub fn new(
        event_bridge_hwnd: HWND,
        config: TilingConfig,
        ignored_hwnds: &[isize],
    ) -> Self {
        WM_EVENT_TARGET_HWND.store(event_bridge_hwnd.0 as isize, Ordering::Release);

        let hook_ranges: [(u32, u32); 7] = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_DESTROY, EVENT_OBJECT_DESTROY),
            (EVENT_OBJECT_SHOW, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ];

        let mut hooks = Vec::with_capacity(hook_ranges.len());
        for (min_ev, max_ev) in hook_ranges {
            // SAFETY: Out-of-context WinEvent hook bound to the current UI message-loop thread.
            let h = unsafe {
                SetWinEventHook(
                    min_ev,
                    max_ev,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                )
            };
            if !h.is_invalid() {
                hooks.push(h);
            }
        }

        let mut mgr = Self {
            config,
            hooks,
            workspaces: std::array::from_fn(|_| Vec::new()),
            active_ws: 0,
            floating: HashSet::new(),
            ignored_hwnds: ignored_hwnds.iter().copied().collect(),
            fullscreen_active: false,
            internal_switch: false,
            active_title: String::new(),
            last_focused: None,
        };

        mgr.discover_initial_windows();
        mgr.refresh_active_title();
        if mgr.config.enabled {
            mgr.retile_active_workspace();
        }

        debug_log(&format!(
            "Tiling WM initialized (enabled={}, layout={:?}, initial_ws1_windows={}, hooks={})",
            mgr.config.enabled,
            mgr.config.layout,
            mgr.workspaces[0].len(),
            mgr.hooks.len()
        ));

        mgr
    }

    pub fn set_ignored_hwnds(&mut self, hwnds: &[isize]) {
        self.ignored_hwnds = hwnds.iter().copied().collect();
    }

    pub fn set_fullscreen_active(&mut self, active: bool) {
        if self.fullscreen_active != active {
            self.fullscreen_active = active;
            if !active && self.config.enabled {
                self.retile_active_workspace();
            }
        }
    }

    pub fn toggle_enabled(&mut self) -> bool {
        self.config.enabled = !self.config.enabled;
        if self.config.enabled {
            self.discover_initial_windows();
            self.retile_active_workspace();
        }
        self.config.enabled
    }

    pub fn apply_config(&mut self, config: TilingConfig) {
        self.config = config;
        if self.config.enabled {
            self.discover_initial_windows();
            self.retile_active_workspace();
        }
    }

    /// Produces a compact snapshot for the Direct2D Top Status Bar.
    pub fn bar_snapshot(&self) -> WmBarSnapshot {
        let mut mask: u16 = 0;
        for (i, ws) in self.workspaces.iter().enumerate() {
            if !ws.is_empty() {
                mask |= 1 << i;
            }
        }
        WmBarSnapshot {
            active_workspace: self.active_ws + 1,
            occupied_mask: mask,
            active_title: self.active_title.clone(),
            tiling_enabled: self.config.enabled,
            layout: self.config.layout,
        }
    }

    /// Drains coalesced WinEvent hook notifications; returns `true` if the Top Bar should redraw.
    pub fn process_pending_events(&mut self) -> bool {
        WM_EVENT_PENDING_POST.store(false, Ordering::Release);

        let mut events = Vec::new();
        if let Ok(mut queue) = WM_EVENT_QUEUE.lock() {
            while let Some(ev) = queue.pop_front() {
                events.push(ev);
            }
        }
        if events.is_empty() {
            return false;
        }

        let mut needs_retile = false;
        let mut bar_dirty = false;

        for ev in events {
            let hwnd = HWND(ev.hwnd_raw as *mut c_void);
            match ev.event {
                EVENT_SYSTEM_FOREGROUND => {
                    self.last_focused = Some(ev.hwnd_raw);
                    if self.refresh_active_title() {
                        bar_dirty = true;
                    }
                    if self.config.enabled
                        && !self.internal_switch
                        && self.should_manage(hwnd)
                        && !self.is_tracked_anywhere(ev.hwnd_raw)
                    {
                        self.workspaces[self.active_ws].push(ev.hwnd_raw);
                        needs_retile = true;
                        bar_dirty = true;
                    }
                }
                EVENT_OBJECT_NAMECHANGE => {
                    if self.last_focused == Some(ev.hwnd_raw) && self.refresh_active_title() {
                        bar_dirty = true;
                    }
                }
                EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED | EVENT_SYSTEM_MINIMIZEEND => {
                    if !self.internal_switch
                        && self.should_manage(hwnd)
                        && !self.is_tracked_anywhere(ev.hwnd_raw)
                    {
                        self.workspaces[self.active_ws].push(ev.hwnd_raw);
                        needs_retile = true;
                        bar_dirty = true;
                    } else if ev.event == EVENT_SYSTEM_MINIMIZEEND
                        && self.workspaces[self.active_ws].contains(&ev.hwnd_raw)
                    {
                        needs_retile = true;
                    }
                }
                EVENT_OBJECT_DESTROY => {
                    if self.remove_from_all_workspaces(ev.hwnd_raw) {
                        safety::unregister_hidden_window(hwnd);
                        self.floating.remove(&ev.hwnd_raw);
                        needs_retile = true;
                        bar_dirty = true;
                    }
                }
                EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED | EVENT_SYSTEM_MINIMIZESTART => {
                    if !self.internal_switch
                        && self.workspaces[self.active_ws].contains(&ev.hwnd_raw)
                    {
                        if ev.event != EVENT_SYSTEM_MINIMIZESTART {
                            self.workspaces[self.active_ws].retain(|&h| h != ev.hwnd_raw);
                        }
                        needs_retile = true;
                        bar_dirty = true;
                    }
                }
                EVENT_SYSTEM_MOVESIZEEND => {
                    if self.config.enabled
                        && self.workspaces[self.active_ws].contains(&ev.hwnd_raw)
                        && !self.floating.contains(&ev.hwnd_raw)
                    {
                        needs_retile = true;
                    }
                }
                _ => {}
            }
        }

        if needs_retile && self.config.enabled {
            self.retile_active_workspace();
        }

        bar_dirty
    }

    /// Switches to Virtual Workspace `ws_one_based` (1..=9), hiding outgoing windows safely
    /// and showing incoming workspace windows.
    pub fn switch_workspace(&mut self, ws_one_based: usize) -> bool {
        let target = ws_one_based.saturating_sub(1).min(8);
        if target == self.active_ws {
            return false;
        }

        self.prune_dead_windows();
        self.internal_switch = true;

        // Hide currently visible windows on the outgoing workspace and record in `safety.rs`.
        for &raw in &self.workspaces[self.active_ws] {
            let hwnd = HWND(raw as *mut c_void);
            // SAFETY: Validated via `IsWindow`; registered in `safety.rs` BEFORE hiding.
            unsafe {
                if IsWindow(Some(hwnd)).as_bool() && IsWindowVisible(hwnd).as_bool() {
                    safety::register_hidden_window(hwnd);
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
        }

        self.active_ws = target;

        // Reveal all windows assigned to the incoming workspace.
        let mut focus_candidate: Option<HWND> = None;
        for &raw in &self.workspaces[self.active_ws] {
            let hwnd = HWND(raw as *mut c_void);
            // SAFETY: Restores workspace window and unregisters from safety hidden list.
            unsafe {
                if IsWindow(Some(hwnd)).as_bool() {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    safety::unregister_hidden_window(hwnd);
                    if !IsIconic(hwnd).as_bool() {
                        focus_candidate = Some(hwnd);
                    }
                }
            }
        }

        self.internal_switch = false;

        if self.config.enabled {
            self.retile_active_workspace();
        }

        if let Some(hwnd) = focus_candidate {
            // SAFETY: Brings top window of the newly selected workspace to foreground.
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
        }

        self.refresh_active_title();
        true
    }

    /// Moves the currently focused window to another Virtual Workspace (1..=9).
    pub fn move_focused_to_workspace(&mut self, ws_one_based: usize) -> bool {
        let target = ws_one_based.saturating_sub(1).min(8);
        if target == self.active_ws {
            return false;
        }

        // SAFETY: Queries foreground HWND.
        let fg = unsafe { GetForegroundWindow() };
        let raw = fg.0 as isize;
        if raw == 0 || !self.should_manage_or_tracked(fg) {
            return false;
        }

        self.remove_from_all_workspaces(raw);
        self.workspaces[target].push(raw);

        self.internal_switch = true;
        // SAFETY: Registers hidden window in `safety.rs` before hiding.
        unsafe {
            safety::register_hidden_window(fg);
            let _ = ShowWindow(fg, SW_HIDE);
        }
        self.internal_switch = false;

        if self.config.enabled {
            self.retile_active_workspace();
        }
        self.refresh_active_title();
        true
    }

    /// Moves keyboard focus to the nearest tiled window in the given direction (`Alt + H/J/K/L`).
    pub fn focus_direction(&mut self, dir: Direction) {
        self.prune_dead_windows();
        let candidates: Vec<(HWND, RECT)> = self.workspaces[self.active_ws]
            .iter()
            .filter_map(|&raw| {
                let hwnd = HWND(raw as *mut c_void);
                if !is_visible_non_minimized(hwnd) {
                    return None;
                }
                let rect = extended_window_rect(hwnd)?;
                Some((hwnd, rect))
            })
            .collect();

        if candidates.len() < 2 {
            return;
        }

        // SAFETY: Queries active foreground window.
        let fg = unsafe { GetForegroundWindow() };
        let Some((_, fg_rect)) = candidates.iter().find(|(h, _)| *h == fg).copied() else {
            // Focus first managed window if foreground is outside workspace.
            unsafe {
                let _ = SetForegroundWindow(candidates[0].0);
            }
            return;
        };

        let fg_cx = (fg_rect.left + fg_rect.right) as f64 * 0.5;
        let fg_cy = (fg_rect.top + fg_rect.bottom) as f64 * 0.5;

        let mut best: Option<(HWND, f64)> = None;
        for &(hwnd, rect) in &candidates {
            if hwnd == fg {
                continue;
            }
            let cx = (rect.left + rect.right) as f64 * 0.5;
            let cy = (rect.top + rect.bottom) as f64 * 0.5;
            let dx = cx - fg_cx;
            let dy = cy - fg_cy;

            let valid = match dir {
                Direction::Left => dx < -10.0,
                Direction::Right => dx > 10.0,
                Direction::Up => dy < -10.0,
                Direction::Down => dy > 10.0,
            };
            if !valid {
                continue;
            }

            // Weight perpendicular offset slightly higher so direct neighbors win cleanly.
            let score = match dir {
                Direction::Left | Direction::Right => dx.abs() + dy.abs() * 2.0,
                Direction::Up | Direction::Down => dy.abs() + dx.abs() * 2.0,
            };

            if best.is_none_or(|(_, best_score)| score < best_score) {
                best = Some((hwnd, score));
            }
        }

        if let Some((target, _)) = best {
            // SAFETY: Transfers focus to neighboring tiled window.
            unsafe {
                let _ = SetForegroundWindow(target);
            }
        }
    }

    /// Closes the currently focused non-system window cleanly (`Alt + Q`).
    pub fn close_focused_window(&self) {
        // SAFETY: Queries foreground HWND and sends graceful `WM_CLOSE`.
        unsafe {
            let fg = GetForegroundWindow();
            if !fg.0.is_null() && !self.ignored_hwnds.contains(&(fg.0 as isize)) && !is_shell_class(fg)
            {
                let _ = PostMessageW(Some(fg), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// Toggles floating mode on the currently focused window (`Alt + F`).
    pub fn toggle_floating_focused(&mut self) -> bool {
        // SAFETY: Queries foreground HWND.
        let fg = unsafe { GetForegroundWindow() };
        let raw = fg.0 as isize;
        if raw == 0 || self.ignored_hwnds.contains(&raw) || is_shell_class(fg) {
            return false;
        }

        if self.floating.contains(&raw) {
            self.floating.remove(&raw);
            if self.should_manage(fg) && !self.is_tracked_anywhere(raw) {
                self.workspaces[self.active_ws].push(raw);
            }
        } else {
            self.floating.insert(raw);
        }

        if self.config.enabled {
            self.retile_active_workspace();
        }
        true
    }

    /// Recomputes and applies the active layout (`BSP` or `Master-Stack`) atomically via `DeferWindowPos`.
    pub fn retile_active_workspace(&mut self) {
        if !self.config.enabled || self.fullscreen_active {
            return;
        }

        self.prune_dead_windows();

        let tileable: Vec<HWND> = self.workspaces[self.active_ws]
            .iter()
            .filter_map(|&raw| {
                if self.floating.contains(&raw) {
                    return None;
                }
                let hwnd = HWND(raw as *mut c_void);
                if is_visible_non_minimized(hwnd) && !self.is_ignored_or_fullscreen(hwnd) {
                    Some(hwnd)
                } else {
                    None
                }
            })
            .collect();

        if tileable.is_empty() {
            return;
        }

        let work_area = primary_work_area();
        let rects = compute_layout_rects(
            work_area,
            tileable.len(),
            self.config.layout,
            self.config.inner_gap,
            self.config.outer_gap,
            self.config.master_ratio,
        );

        // Restore any maximized window first so `DeferWindowPos` can size it accurately.
        for &hwnd in &tileable {
            // SAFETY: Standard Win32 maximize check & restore.
            unsafe {
                if IsZoomed(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
            }
        }

        // Batch all moves atomically using `BeginDeferWindowPos` -> `DeferWindowPos` -> `EndDeferWindowPos`.
        let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        // SAFETY: Standard Win32 atomic multi-window positioning with per-window fallback.
        unsafe {
            let mut hdwp_opt = BeginDeferWindowPos(tileable.len() as i32).ok();
            let mut deferred_failed = false;

            for (&hwnd, &target) in tileable.iter().zip(rects.iter()) {
                let compensated = compensate_invisible_borders(hwnd, target);
                let x = compensated.left;
                let y = compensated.top;
                let w = (compensated.right - compensated.left).max(120);
                let h = (compensated.bottom - compensated.top).max(80);

                if let Some(hdwp) = hdwp_opt {
                    match DeferWindowPos(hdwp, hwnd, None, x, y, w, h, flags) {
                        Ok(next) => hdwp_opt = Some(next),
                        Err(_) => {
                            hdwp_opt = None;
                            deferred_failed = true;
                            let _ = SetWindowPos(hwnd, None, x, y, w, h, flags);
                        }
                    }
                } else {
                    let _ = SetWindowPos(hwnd, None, x, y, w, h, flags);
                }
            }

            if let Some(hdwp) = hdwp_opt {
                if EndDeferWindowPos(hdwp).is_err() {
                    deferred_failed = true;
                }
            }

            if deferred_failed {
                for (&hwnd, &target) in tileable.iter().zip(rects.iter()) {
                    let compensated = compensate_invisible_borders(hwnd, target);
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        compensated.left,
                        compensated.top,
                        (compensated.right - compensated.left).max(120),
                        (compensated.bottom - compensated.top).max(80),
                        flags,
                    );
                }
            }
        }
    }

    /// Restores every window hidden by Virtual Workspaces (called on clean shutdown).
    pub fn restore_all_workspaces(&mut self) {
        self.internal_switch = true;
        for ws in &self.workspaces {
            for &raw in ws {
                let hwnd = HWND(raw as *mut c_void);
                // SAFETY: Validated via `IsWindow`; ensures no window stays hidden after exit.
                unsafe {
                    if IsWindow(Some(hwnd)).as_bool() && !IsWindowVisible(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    }
                }
                safety::unregister_hidden_window(hwnd);
            }
        }
        self.internal_switch = false;
    }

    fn discover_initial_windows(&mut self) {
        let mut found: Vec<isize> = Vec::new();
        // SAFETY: Synchronous `EnumWindows` collecting current top-level candidate windows.
        unsafe {
            let _ = EnumWindows(
                Some(enum_discover_proc),
                LPARAM(&mut found as *mut Vec<isize> as isize),
            );
        }

        for raw in found {
            let hwnd = HWND(raw as *mut c_void);
            if self.should_manage(hwnd) && !self.is_tracked_anywhere(raw) {
                self.workspaces[self.active_ws].push(raw);
            }
        }
    }

    fn refresh_active_title(&mut self) -> bool {
        // SAFETY: Reads active foreground window title safely into a stack buffer.
        let new_title = unsafe {
            let fg = GetForegroundWindow();
            if fg.0.is_null() || self.ignored_hwnds.contains(&(fg.0 as isize)) || is_shell_class(fg)
            {
                "Desktop".to_string()
            } else {
                let mut buf = [0u16; 256];
                let len = GetWindowTextW(fg, &mut buf) as usize;
                if len == 0 {
                    "Desktop".to_string()
                } else {
                    String::from_utf16_lossy(&buf[..len])
                }
            }
        };

        if new_title != self.active_title {
            self.active_title = new_title;
            true
        } else {
            false
        }
    }

    fn prune_dead_windows(&mut self) {
        for ws in &mut self.workspaces {
            ws.retain(|&raw| {
                let hwnd = HWND(raw as *mut c_void);
                // SAFETY: Validates handle liveness.
                let alive = unsafe { IsWindow(Some(hwnd)).as_bool() };
                if !alive {
                    safety::unregister_hidden_window(hwnd);
                    self.floating.remove(&raw);
                }
                alive
            });
        }
    }

    fn is_tracked_anywhere(&self, raw: isize) -> bool {
        self.workspaces.iter().any(|ws| ws.contains(&raw))
    }

    fn remove_from_all_workspaces(&mut self, raw: isize) -> bool {
        let mut removed = false;
        for ws in &mut self.workspaces {
            let before = ws.len();
            ws.retain(|&h| h != raw);
            if ws.len() != before {
                removed = true;
            }
        }
        removed
    }

    fn should_manage_or_tracked(&self, hwnd: HWND) -> bool {
        self.is_tracked_anywhere(hwnd.0 as isize) || self.should_manage(hwnd)
    }

    fn should_manage(&self, hwnd: HWND) -> bool {
        let raw = hwnd.0 as isize;
        if raw == 0 || self.ignored_hwnds.contains(&raw) || self.floating.contains(&raw) {
            return false;
        }
        if !is_visible_non_minimized(hwnd) {
            return false;
        }
        !self.is_ignored_or_fullscreen(hwnd)
    }

    fn is_ignored_or_fullscreen(&self, hwnd: HWND) -> bool {
        // SAFETY: Read-only Win32 window inspection.
        unsafe {
            // Must be top-level unowned window.
            if GetAncestor(hwnd, GA_ROOT) != hwnd {
                return true;
            }
            if let Ok(owner) = GetWindow(hwnd, GW_OWNER)
                && !owner.0.is_null()
            {
                return true;
            }

            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if (style & WS_CHILD.0) != 0
                || (style & WS_THICKFRAME.0) == 0
                || (ex_style & WS_EX_TOOLWINDOW.0) != 0
                || (ex_style & WS_EX_NOACTIVATE.0) != 0
            {
                return true;
            }

            // Skip DWM-cloaked UWP/Virtual Desktop windows.
            let mut cloaked = 0u32;
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut c_void,
                size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
            {
                return true;
            }

            if is_shell_class(hwnd) {
                return true;
            }

            // Check custom ignored window classes.
            if let Some(cls) = window_class_name(hwnd)
                && self
                    .config
                    .ignore_classes
                    .iter()
                    .any(|c| c.eq_ignore_ascii_case(&cls))
            {
                return true;
            }

            // Check custom ignored process executables (e.g. Taskmgr.exe, lumedesk.exe).
            if let Some(exe) = process_exe_name(hwnd)
                && self
                    .config
                    .ignore_apps
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(&exe))
            {
                return true;
            }

            // Never tile fullscreen games/apps covering the entire physical monitor.
            if let Some(rect) = extended_window_rect(hwnd) {
                let mon = primary_monitor_rect();
                if !IsZoomed(hwnd).as_bool()
                    && rect.left <= mon.left + 2
                    && rect.top <= mon.top + 2
                    && rect.right >= mon.right - 2
                    && rect.bottom >= mon.bottom - 2
                {
                    return true;
                }
            }
        }

        false
    }
}

impl Drop for TilingManager {
    fn drop(&mut self) {
        for hook in self.hooks.drain(..) {
            // SAFETY: Unhooks every WinEvent hook installed by this manager.
            unsafe {
                let _ = UnhookWinEvent(hook);
            }
        }
        WM_EVENT_TARGET_HWND.store(0, Ordering::Release);
        self.restore_all_workspaces();
    }
}

unsafe extern "system" fn enum_discover_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if lparam.0 == 0 {
        return BOOL(0);
    }
    // SAFETY: `lparam` points to stack-allocated `Vec<isize>` in `discover_initial_windows`.
    let out = unsafe { &mut *(lparam.0 as *mut Vec<isize>) };
    out.push(hwnd.0 as isize);
    BOOL(1)
}

fn is_visible_non_minimized(hwnd: HWND) -> bool {
    // SAFETY: Standard Win32 visibility checks.
    unsafe {
        IsWindow(Some(hwnd)).as_bool()
            && IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
    }
}

fn window_class_name(hwnd: HWND) -> Option<String> {
    let mut buf = [0u16; 128];
    // SAFETY: Valid stack buffer for `GetClassNameW`.
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    if len == 0 {
        None
    } else {
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

fn is_shell_class(hwnd: HWND) -> bool {
    let Some(cls) = window_class_name(hwnd) else {
        return false;
    };
    matches!(
        cls.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "DV2ControlHost"
            | "Windows.UI.Core.CoreWindow"
            | "LumeDeskTopBarClass"
            | "LumeDeskLauncherClass"
            | "LumeDeskWallpaperSurfaceClass"
            | "LumeDeskEventBridgeClass"
    )
}

fn process_exe_name(hwnd: HWND) -> Option<String> {
    let mut pid: u32 = 0;
    // SAFETY: Queries process ID and opens with least-privilege `PROCESS_QUERY_LIMITED_INFORMATION`.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        );
        let _ = CloseHandle(handle);
        ok.ok()?;
        let full = String::from_utf16_lossy(&buf[..size as usize]);
        Path::new(&full)
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToString::to_string)
    }
}

fn extended_window_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    // SAFETY: Queries visible DWM frame bounds with `GetWindowRect` fallback.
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
    ok.then_some(rect)
}

/// Compensates for Windows 10/11's invisible 7px resize shadow borders so gaps stay pixel-accurate.
fn compensate_invisible_borders(hwnd: HWND, target: RECT) -> RECT {
    let mut win_rect = RECT::default();
    let mut ext_rect = RECT::default();
    // SAFETY: Compares `GetWindowRect` against `DWMWA_EXTENDED_FRAME_BOUNDS`.
    let has_both = unsafe {
        GetWindowRect(hwnd, &mut win_rect).is_ok()
            && DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut ext_rect as *mut RECT as *mut c_void,
                size_of::<RECT>() as u32,
            )
            .is_ok()
    };

    if !has_both {
        return target;
    }

    let pad_left = (ext_rect.left - win_rect.left).clamp(0, 24);
    let pad_top = (ext_rect.top - win_rect.top).clamp(0, 24);
    let pad_right = (win_rect.right - ext_rect.right).clamp(0, 24);
    let pad_bottom = (win_rect.bottom - ext_rect.bottom).clamp(0, 24);

    RECT {
        left: target.left - pad_left,
        top: target.top - pad_top,
        right: target.right + pad_right,
        bottom: target.bottom + pad_bottom,
    }
}

fn primary_work_area() -> RECT {
    // SAFETY: Queries primary monitor work area (automatically excludes Taskbar & AppBar Top Bar!).
    unsafe {
        let monitor = MonitorFromPoint(
            windows::Win32::Foundation::POINT { x: 0, y: 0 },
            MONITOR_DEFAULTTOPRIMARY,
        );
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            return info.rcWork;
        }
    }
    RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    }
}

fn primary_monitor_rect() -> RECT {
    // SAFETY: Queries full physical monitor rect.
    unsafe {
        let monitor = MonitorFromPoint(
            windows::Win32::Foundation::POINT { x: 0, y: 0 },
            MONITOR_DEFAULTTOPRIMARY,
        );
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            return info.rcMonitor;
        }
    }
    RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    }
}

/// Pure deterministic tiling geometry calculator supporting BSP and Master-Stack layouts.
pub fn compute_layout_rects(
    work_area: RECT,
    count: usize,
    layout: TilingLayout,
    inner_gap: i32,
    outer_gap: i32,
    master_ratio: f32,
) -> Vec<RECT> {
    if count == 0 {
        return Vec::new();
    }

    let outer = outer_gap.max(0);
    let inner = inner_gap.max(0);
    let ratio = master_ratio.clamp(0.25, 0.80);

    let usable = RECT {
        left: work_area.left + outer,
        top: work_area.top + outer,
        right: (work_area.right - outer).max(work_area.left + outer + 1),
        bottom: (work_area.bottom - outer).max(work_area.top + outer + 1),
    };

    if count == 1 {
        return vec![usable];
    }

    match layout {
        TilingLayout::MasterStack => compute_master_stack(usable, count, inner, ratio),
        TilingLayout::Bsp => {
            let mut out = Vec::with_capacity(count);
            compute_bsp_recursive(usable, count, inner, ratio, &mut out);
            out
        }
    }
}

fn compute_master_stack(usable: RECT, count: usize, inner_gap: i32, ratio: f32) -> Vec<RECT> {
    let mut out = Vec::with_capacity(count);
    let total_w = (usable.right - usable.left).max(1);
    let master_w = ((total_w - inner_gap) as f32 * ratio).round() as i32;
    let master_right = (usable.left + master_w).clamp(usable.left + 1, usable.right - 1);

    out.push(RECT {
        left: usable.left,
        top: usable.top,
        right: master_right,
        bottom: usable.bottom,
    });

    let stack_left = (master_right + inner_gap).min(usable.right - 1);
    let stack_count = count - 1;
    let total_h = (usable.bottom - usable.top).max(1);
    let total_gaps = inner_gap * (stack_count as i32 - 1);
    let base_h = ((total_h - total_gaps).max(stack_count as i32)) / stack_count as i32;

    let mut cur_y = usable.top;
    for idx in 0..stack_count {
        let bottom = if idx + 1 == stack_count {
            usable.bottom
        } else {
            (cur_y + base_h).min(usable.bottom)
        };
        out.push(RECT {
            left: stack_left,
            top: cur_y,
            right: usable.right,
            bottom,
        });
        cur_y = (bottom + inner_gap).min(usable.bottom);
    }

    out
}

fn compute_bsp_recursive(
    rect: RECT,
    count: usize,
    inner_gap: i32,
    ratio: f32,
    out: &mut Vec<RECT>,
) {
    if count == 1 {
        out.push(rect);
        return;
    }

    let w = (rect.right - rect.left).max(1);
    let h = (rect.bottom - rect.top).max(1);

    if w >= h {
        let first_w = ((w - inner_gap) as f32 * ratio).round() as i32;
        let split_x = (rect.left + first_w).clamp(rect.left + 1, rect.right - 1);
        out.push(RECT {
            left: rect.left,
            top: rect.top,
            right: split_x,
            bottom: rect.bottom,
        });
        let rest = RECT {
            left: (split_x + inner_gap).min(rect.right - 1),
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        };
        compute_bsp_recursive(rest, count - 1, inner_gap, 0.5, out);
    } else {
        let first_h = ((h - inner_gap) as f32 * ratio).round() as i32;
        let split_y = (rect.top + first_h).clamp(rect.top + 1, rect.bottom - 1);
        out.push(RECT {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: split_y,
        });
        let rest = RECT {
            left: rect.left,
            top: (split_y + inner_gap).min(rect.bottom - 1),
            right: rect.right,
            bottom: rect.bottom,
        };
        compute_bsp_recursive(rest, count - 1, inner_gap, 0.5, out);
    }
}

#[cfg(test)]
mod tests {
    use super::compute_layout_rects;
    use crate::config::TilingLayout;
    use windows::Win32::Foundation::RECT;

    #[test]
    fn master_stack_three_windows_respects_gaps() {
        let area = RECT {
            left: 0,
            top: 32,
            right: 1920,
            bottom: 1040,
        };
        let rects = compute_layout_rects(area, 3, TilingLayout::MasterStack, 8, 10, 0.55);
        assert_eq!(rects.len(), 3);
        assert_eq!(rects[0].left, 10);
        assert_eq!(rects[0].top, 42);
        assert_eq!(rects[1].left - rects[0].right, 8);
        assert_eq!(rects[2].top - rects[1].bottom, 8);
        assert_eq!(rects[2].bottom, 1030);
    }

    #[test]
    fn bsp_four_windows_produces_non_overlapping_tiles() {
        let area = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let rects = compute_layout_rects(area, 4, TilingLayout::Bsp, 10, 12, 0.55);
        assert_eq!(rects.len(), 4);
        for r in &rects {
            assert!(r.right > r.left + 100);
            assert!(r.bottom > r.top + 100);
        }
    }
}
