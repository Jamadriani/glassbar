use crate::accent::{discover_taskbars, monitor_device_info, TaskbarInfo};
use crate::config::{CompiledRule, Config, ResolvedAppearance, RuleCondition, TaskbarMode};
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, RECT, TRUE};
use windows_sys::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetLayeredWindowAttributes, GetWindowLongW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed,
    SendMessageTimeoutW, GWL_EXSTYLE, GWL_STYLE, LWA_ALPHA, SMTO_ABORTIFHUNG, WM_GETTEXT, WS_CHILD,
    WS_EX_LAYERED, WS_EX_TOOLWINDOW,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellOverlayState {
    None,
    StartOpened,
    SearchOpened,
    TaskViewOpened,
}

#[derive(Debug, Clone)]
pub(crate) struct TopWindowInfo {
    pub monitor: HMONITOR,
    pub is_focused: bool,
    pub is_maximized: bool,
    pub is_fullscreen: bool,
    pub process_lower: String,
    pub class_lower: String,
    pub title_lower: String,
}

/// Everything about a window that can change the taskbar and is cheap to read.
///
/// Both the full scan and the per-event check read it through `WindowFacts::read`, so an event
/// is only ever ignored when a full scan would have reached the same answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WindowFacts {
    monitor: HMONITOR,
    is_maximized: bool,
    is_fullscreen: bool,
}

impl WindowFacts {
    /// `None` when the window cannot affect the taskbar in its current state.
    fn read(hwnd: HWND, cfg: &Config) -> Option<Self> {
        unsafe {
            if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
                return None;
            }
            let is_maximized = IsZoomed(hwnd) != 0;
            // Without rules only maximized or fullscreen windows count, so most windows
            // are settled here before any call that has to enter the kernel.
            let any_window_counts = !cfg.rules.is_empty();
            if !any_window_counts && !is_maximized && !cfg.fullscreen.enabled {
                return None;
            }
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            if (style & WS_CHILD) != 0 {
                return None;
            }
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if (ex_style & WS_EX_TOOLWINDOW) != 0 {
                return None;
            }
            // Skip completely invisible layered overlay windows (LWA_ALPHA == 0).
            if (ex_style & WS_EX_LAYERED) != 0 {
                let mut alpha: u8 = 255;
                let mut flags: u32 = 0;
                if GetLayeredWindowAttributes(hwnd, null_mut(), &mut alpha, &mut flags) != 0
                    && (flags & LWA_ALPHA) != 0
                    && alpha == 0
                {
                    return None;
                }
            }
            // Skip zero-area helper windows.
            let mut wr: RECT = std::mem::zeroed();
            if GetWindowRect(hwnd, &mut wr) == 0 || wr.right <= wr.left || wr.bottom <= wr.top {
                return None;
            }
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let is_fullscreen = cfg.fullscreen.enabled && is_window_fullscreen(hwnd, monitor, wr);
            if !any_window_counts && !is_maximized && !is_fullscreen {
                return None;
            }
            Some(Self {
                monitor,
                is_maximized,
                is_fullscreen,
            })
        }
    }
}

/// Fast, cached Windows 10 desktop & window state detector.
pub struct StateDetector {
    /// Window -> owning PID and lowercase executable name (e.g., `"code.exe"`).
    process_cache: HashMap<isize, (u32, String)>,
    /// Windows that counted in the last scan, with what was true of them then.
    seen: Vec<(HWND, WindowFacts)>,
    seen_foreground: HWND,
    /// The answer depends on window titles, which change without any event we listen to.
    title_sensitive: bool,
    /// False until a scan has run, and after anything that invalidates `seen`.
    primed: bool,
}

impl StateDetector {
    pub fn new() -> Self {
        Self {
            process_cache: HashMap::with_capacity(64),
            seen: Vec::with_capacity(16),
            seen_foreground: null_mut(),
            title_sensitive: false,
            primed: false,
        }
    }

    /// Drop what is cached about a destroyed window.
    pub fn forget(&mut self, hwnd: HWND) {
        self.process_cache.remove(&(hwnd as isize));
    }

    /// Forget everything; the next event is always evaluated in full.
    pub fn clear_cache(&mut self) {
        self.process_cache.clear();
        self.primed = false;
    }

    /// Could this event have changed the answer given by the last `evaluate_all`?
    ///
    /// `cloak_changed` is set for cloaking events: cloaking is not part of `WindowFacts`
    /// because reading it is slow, and Windows reports every change to it.
    pub fn event_matters(&self, cfg: &Config, hwnd: HWND, cloak_changed: bool) -> bool {
        if !self.primed || self.title_sensitive {
            return true;
        }
        let (was, now) = self.facts_then_and_now(cfg, hwnd);
        was != now || (cloak_changed && now.is_some()) || self.foreground_moved()
    }

    /// True when this window alone is no longer what the last scan saw.
    pub fn window_changed(&self, cfg: &Config, hwnd: HWND) -> bool {
        let (was, now) = self.facts_then_and_now(cfg, hwnd);
        was != now
    }

    fn facts_then_and_now(
        &self,
        cfg: &Config,
        hwnd: HWND,
    ) -> (Option<WindowFacts>, Option<WindowFacts>) {
        let was = self.seen.iter().find(|(h, _)| *h == hwnd).map(|(_, f)| *f);
        let now = needs_window_scan(cfg)
            .then(|| WindowFacts::read(hwnd, cfg))
            .flatten();
        (was, now)
    }

    /// True when the foreground window is not the one last evaluated.
    pub fn foreground_moved(&self) -> bool {
        unsafe { GetForegroundWindow() != self.seen_foreground }
    }

    fn process_name_lower(&mut self, hwnd: HWND) -> String {
        let pid = get_window_pid(hwnd);
        if pid == 0 {
            return String::new();
        }
        // Checking the PID too covers a recycled window handle.
        if let Some((cached_pid, name)) = self.process_cache.get(&(hwnd as isize)) {
            if *cached_pid == pid {
                return name.clone();
            }
        }
        let name = query_process_exe_lower(pid);
        if self.process_cache.len() >= 256 {
            self.process_cache.clear();
        }
        self.process_cache
            .insert(hwnd as isize, (pid, name.clone()));
        name
    }

    /// Evaluate the desired appearance for every discovered taskbar.
    pub fn evaluate_all(
        &mut self,
        cfg: &Config,
        taskbars: &[TaskbarInfo],
    ) -> Vec<(HWND, ResolvedAppearance)> {
        let fg_hwnd = unsafe { GetForegroundWindow() };
        self.seen_foreground = fg_hwnd;
        self.title_sensitive = cfg.rules.iter().any(|r| r.title_lower.is_some());
        self.seen.clear();
        self.primed = true;
        let (shell_overlay, overlay_monitor) = self.detect_shell_overlay(fg_hwnd);
        let battery_saver = cfg.battery_saver.enabled && is_battery_saver_active();

        let windows = if needs_window_scan(cfg) {
            self.collect_relevant_windows(cfg, fg_hwnd)
        } else {
            Vec::new()
        };

        let mut results = Vec::with_capacity(taskbars.len());
        for tb in taskbars {
            let app = resolve_for_taskbar(
                cfg,
                tb,
                shell_overlay,
                overlay_monitor,
                battery_saver,
                &windows,
            );
            results.push((tb.hwnd, app));
        }
        results
    }

    fn detect_shell_overlay(&mut self, fg_hwnd: HWND) -> (ShellOverlayState, HMONITOR) {
        if fg_hwnd.is_null() {
            return (ShellOverlayState::None, null_mut());
        }
        let cls = get_class_name_lower(fg_hwnd);
        if cls == "multitaskingviewframe" || cls == "xamlexplorerhostislandwindow" {
            // Task View covers all monitors.
            return (ShellOverlayState::TaskViewOpened, null_mut());
        }

        let proc_name = self.process_name_lower(fg_hwnd);
        let mon = unsafe { MonitorFromWindow(fg_hwnd, MONITOR_DEFAULTTONEAREST) };

        match proc_name.as_str() {
            "startmenuexperiencehost.exe" => return (ShellOverlayState::StartOpened, mon),
            "searchapp.exe" | "searchui.exe" | "searchhost.exe" => {
                return (ShellOverlayState::SearchOpened, mon);
            }
            "shellexperiencehost.exe" => {
                if cls == "windows.ui.core.corewindow" {
                    self.title_sensitive = true;
                    let title = get_window_title_lower(fg_hwnd);
                    if title.contains("start") {
                        return (ShellOverlayState::StartOpened, mon);
                    }
                    if title.contains("search") || title.contains("cortana") {
                        return (ShellOverlayState::SearchOpened, mon);
                    }
                }
            }
            "explorer.exe" if cls == "windows.ui.core.corewindow" => {
                self.title_sensitive = true;
                let title = get_window_title_lower(fg_hwnd);
                if title.contains("task view") {
                    return (ShellOverlayState::TaskViewOpened, null_mut());
                }
            }
            _ => {}
        }

        (ShellOverlayState::None, null_mut())
    }

    fn collect_relevant_windows(&mut self, cfg: &Config, fg_hwnd: HWND) -> Vec<TopWindowInfo> {
        struct EnumCtx<'a> {
            detector: &'a mut StateDetector,
            cfg: &'a Config,
            fg_hwnd: HWND,
            need_title: bool,
            out: Vec<TopWindowInfo>,
        }

        unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam as *mut EnumCtx);
            let Some(facts) = WindowFacts::read(hwnd, ctx.cfg) else {
                return TRUE;
            };
            // Remembered even if a filter below rejects it: class and process never change,
            // and cloaking has its own events.
            ctx.detector.seen.push((hwnd, facts));
            if is_window_cloaked(hwnd) {
                return TRUE;
            }
            let is_focused = hwnd == ctx.fg_hwnd;

            let class_lower = get_class_name_lower(hwnd);
            // Never let taskbar windows themselves trigger maximized/fullscreen/app states.
            if class_lower == "shell_traywnd" || class_lower == "shell_secondarytraywnd" {
                return TRUE;
            }
            if ctx
                .cfg
                .ignore_classes_lower
                .iter()
                .any(|c| c == &class_lower)
            {
                return TRUE;
            }

            let process_lower = ctx.detector.process_name_lower(hwnd);
            if ctx
                .cfg
                .ignore_processes_lower
                .iter()
                .any(|p| p == &process_lower)
            {
                return TRUE;
            }

            let title_lower = if ctx.need_title {
                get_window_title_lower(hwnd)
            } else {
                String::new()
            };

            ctx.out.push(TopWindowInfo {
                monitor: facts.monitor,
                is_focused,
                is_maximized: facts.is_maximized,
                is_fullscreen: facts.is_fullscreen,
                process_lower,
                class_lower,
                title_lower,
            });
            TRUE
        }

        let need_title = cfg.rules.iter().any(|r| r.title_lower.is_some());
        let mut ctx = EnumCtx {
            detector: self,
            cfg,
            fg_hwnd,
            need_title,
            out: Vec::with_capacity(16),
        };
        unsafe {
            EnumWindows(Some(enum_cb), &mut ctx as *mut EnumCtx as LPARAM);
        }
        ctx.out
    }
}

/// Only scan windows if any state or rule actually depends on them.
fn needs_window_scan(cfg: &Config) -> bool {
    cfg.maximized.enabled || cfg.fullscreen.enabled || !cfg.rules.is_empty()
}

pub(crate) fn resolve_for_taskbar(
    cfg: &Config,
    tb: &TaskbarInfo,
    shell_overlay: ShellOverlayState,
    overlay_monitor: HMONITOR,
    battery_saver: bool,
    windows: &[TopWindowInfo],
) -> ResolvedAppearance {
    // Check per-monitor override first (exact display name, then "primary"/"secondary").
    let mon_override = cfg.monitors.get(&tb.monitor_name_lower).or_else(|| {
        let role_key = if tb.is_primary {
            "primary"
        } else {
            "secondary"
        };
        cfg.monitors.get(role_key)
    });

    if let Some(ov) = mon_override {
        if !ov.enabled {
            return ResolvedAppearance {
                mode: TaskbarMode::Normal,
                ..Default::default()
            };
        }
    }

    // 1. Shell overlays (Start Menu / Search / Task View) take highest priority.
    let overlay_applies = !cfg.general.per_monitor_states
        || overlay_monitor.is_null()
        || overlay_monitor == tb.monitor;

    if overlay_applies {
        match shell_overlay {
            ShellOverlayState::StartOpened if cfg.start_opened.enabled => {
                return cfg.start_opened.appearance;
            }
            ShellOverlayState::SearchOpened if cfg.search_opened.enabled => {
                return cfg.search_opened.appearance;
            }
            ShellOverlayState::TaskViewOpened if cfg.task_view_opened.enabled => {
                return cfg.task_view_opened.appearance;
            }
            _ => {}
        }
    }

    // 2. Per-app / per-window rules (first matching rule wins).
    for rule in &cfg.rules {
        if !rule_applies_to_monitor(rule, tb) {
            continue;
        }
        if windows.iter().any(|w| {
            (!cfg.general.per_monitor_states || w.monitor == tb.monitor)
                && rule_matches_window(rule, w)
        }) {
            return rule.appearance;
        }
    }

    // 3. Fullscreen window state.
    if cfg.fullscreen.enabled {
        let has_fs = windows.iter().any(|w| {
            w.is_fullscreen && (!cfg.general.per_monitor_states || w.monitor == tb.monitor)
        });
        if has_fs {
            return cfg.fullscreen.appearance;
        }
    }

    // 4. Maximized window state.
    if cfg.maximized.enabled {
        let has_max = windows.iter().any(|w| {
            w.is_maximized && (!cfg.general.per_monitor_states || w.monitor == tb.monitor)
        });
        if has_max {
            if let Some(ov) = mon_override.and_then(|o| o.maximized) {
                return ov;
            }
            return cfg.maximized.appearance;
        }
    }

    // 5. Battery saver state.
    if battery_saver && cfg.battery_saver.enabled {
        return cfg.battery_saver.appearance;
    }

    // 6. Default state (with optional per-monitor default override).
    if let Some(ov) = mon_override.and_then(|o| o.default) {
        return ov;
    }
    cfg.default
}

fn rule_applies_to_monitor(rule: &CompiledRule, tb: &TaskbarInfo) -> bool {
    if rule.monitors_lower.is_empty() {
        return true;
    }
    let role = if tb.is_primary {
        "primary"
    } else {
        "secondary"
    };
    rule.monitors_lower
        .iter()
        .any(|m| m == &tb.monitor_name_lower || m == role)
}

fn rule_matches_window(rule: &CompiledRule, w: &TopWindowInfo) -> bool {
    let cond_ok = match rule.when {
        RuleCondition::Focused => w.is_focused,
        RuleCondition::Maximized => w.is_maximized,
        RuleCondition::Visible => true,
        RuleCondition::FocusedOrMaximized => w.is_focused || w.is_maximized,
    };
    if !cond_ok {
        return false;
    }
    if let Some(ref p) = rule.process_lower {
        if &w.process_lower != p {
            return false;
        }
    }
    if let Some(ref c) = rule.class_lower {
        if &w.class_lower != c {
            return false;
        }
    }
    if let Some(ref t) = rule.title_lower {
        if !w.title_lower.contains(t.as_str()) {
            return false;
        }
    }
    true
}

fn is_battery_saver_active() -> bool {
    unsafe {
        let mut status: SYSTEM_POWER_STATUS = std::mem::zeroed();
        if GetSystemPowerStatus(&mut status) != 0 {
            return status.SystemStatusFlag == 1;
        }
    }
    false
}

fn is_window_cloaked(hwnd: HWND) -> bool {
    unsafe {
        let mut cloaked: u32 = 0;
        let hr = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            &mut cloaked as *mut u32 as *mut c_void,
            size_of::<u32>() as u32,
        );
        hr == 0 && cloaked != 0
    }
}

fn is_window_fullscreen(hwnd: HWND, monitor: HMONITOR, fallback_rect: RECT) -> bool {
    if monitor.is_null() {
        return false;
    }
    unsafe {
        let mut wr: RECT = std::mem::zeroed();
        let hr = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut wr as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        );
        if hr != 0 {
            wr = fallback_rect;
        }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut mi) == 0 {
            return false;
        }
        let mr = mi.rcMonitor;
        wr.left <= mr.left && wr.top <= mr.top && wr.right >= mr.right && wr.bottom >= mr.bottom
    }
}

pub fn get_window_pid(hwnd: HWND) -> u32 {
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    pid
}

pub fn get_class_name_lower(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize]).to_ascii_lowercase()
}

/// Timeout-safe window title read (`SendMessageTimeoutW` with `SMTO_ABORTIFHUNG` and 25 ms cap)
/// so a busy or hung external app window can never stall GlassBar.
pub fn get_window_title_lower(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let mut chars_copied: usize = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_GETTEXT,
            buf.len(),
            buf.as_mut_ptr() as isize,
            SMTO_ABORTIFHUNG,
            25,
            &mut chars_copied,
        )
    };
    if ok == 0 || chars_copied == 0 {
        return String::new();
    }
    let len = chars_copied.min(buf.len());
    String::from_utf16_lossy(&buf[..len]).to_ascii_lowercase()
}

fn query_process_exe_lower(pid: u32) -> String {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 512];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size);
        CloseHandle(handle);
        if ok == 0 || size == 0 {
            return String::new();
        }
        let full = String::from_utf16_lossy(&buf[..size as usize]);
        full.rsplit(['\\', '/'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    }
}

/// Diagnostic printout for `--print-windows`: helps users author `[[rules]]` and `[monitors]`.
pub fn print_diagnostics() {
    println!("=== GlassBar Diagnostics ===");
    let taskbars = discover_taskbars();
    println!("\nDetected Taskbars ({}):", taskbars.len());
    for tb in &taskbars {
        println!(
            "  HWND=0x{:X} | primary={} | monitor={} (config key: \"{}\")",
            tb.hwnd as usize, tb.is_primary, tb.raw_device_name, tb.monitor_name_lower
        );
    }

    println!("\nVisible Top-Level Windows:");
    unsafe extern "system" fn dump_cb(hwnd: HWND, _: LPARAM) -> BOOL {
        if IsWindowVisible(hwnd) == 0 || is_window_cloaked(hwnd) {
            return TRUE;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if (style & WS_CHILD) != 0 {
            return TRUE;
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW) != 0 {
            return TRUE;
        }
        let pid = get_window_pid(hwnd);
        let proc_name = query_process_exe_lower(pid);
        let cls = get_class_name_lower(hwnd);
        let title = get_window_title_lower(hwnd);
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let (dev, _) = monitor_device_info(mon);
        let max = IsZoomed(hwnd) != 0;
        let min = IsIconic(hwnd) != 0;
        println!(
            "  process={:<24} | class={:<28} | max={:<5} | min={:<5} | mon={:<12} | title=\"{}\"",
            proc_name, cls, max, min, dev, title
        );
        TRUE
    }
    unsafe {
        EnumWindows(Some(dump_cb), 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DEFAULT_CONFIG_TOML;

    fn mon(id: usize) -> HMONITOR {
        id as HMONITOR
    }

    fn taskbar(id: usize, primary: bool, name: &str) -> TaskbarInfo {
        TaskbarInfo {
            hwnd: (id + 100) as HWND,
            monitor: mon(id),
            is_primary: primary,
            monitor_name_lower: name.to_string(),
            raw_device_name: format!(r"\\.\{}", name.to_ascii_uppercase()),
        }
    }

    fn win(
        mon_id: usize,
        proc_name: &str,
        cls: &str,
        title: &str,
        focused: bool,
        maximized: bool,
        fullscreen: bool,
    ) -> TopWindowInfo {
        TopWindowInfo {
            monitor: mon(mon_id),
            is_focused: focused,
            is_maximized: maximized,
            is_fullscreen: fullscreen,
            process_lower: proc_name.to_string(),
            class_lower: cls.to_string(),
            title_lower: title.to_string(),
        }
    }

    #[test]
    fn priority_order_overlays_rules_fullscreen_maximized_battery_default() {
        let toml = r##"
[states.default]
mode = "clear"
color = "#00000000"

[states.battery_saver]
enabled = true
mode = "opaque"
color = "#010101"

[states.maximized]
enabled = true
mode = "acrylic"
color = "#020202"
opacity = 0.8

[states.fullscreen]
enabled = true
mode = "normal"

[states.start_opened]
enabled = true
mode = "blur"
color = "#030303"
opacity = 0.7

[[rules]]
process = "code.exe"
when = "focused"
mode = "opaque"
color = "#1E1E1E"
"##;
        let cfg = Config::from_toml_str(toml).unwrap();
        let tb1 = taskbar(1, true, "display1");

        // Default
        let app = resolve_for_taskbar(&cfg, &tb1, ShellOverlayState::None, null_mut(), false, &[]);
        assert_eq!(app.mode, TaskbarMode::Clear);

        // Battery saver beats default
        let app = resolve_for_taskbar(&cfg, &tb1, ShellOverlayState::None, null_mut(), true, &[]);
        assert_eq!(app.color.r, 0x01);

        // Maximized beats battery saver
        let max_w = [win(1, "notepad.exe", "notepad", "doc", false, true, false)];
        let app = resolve_for_taskbar(
            &cfg,
            &tb1,
            ShellOverlayState::None,
            null_mut(),
            true,
            &max_w,
        );
        assert_eq!(app.mode, TaskbarMode::Acrylic);
        assert_eq!(app.color.r, 0x02);

        // Fullscreen beats maximized
        let fs_w = [win(1, "game.exe", "game", "game", true, true, true)];
        let app = resolve_for_taskbar(&cfg, &tb1, ShellOverlayState::None, null_mut(), true, &fs_w);
        assert_eq!(app.mode, TaskbarMode::Normal);

        // Per-app rule beats fullscreen & maximized
        let rule_w = [win(
            1,
            "code.exe",
            "chrome_widgetwin_1",
            "main.rs",
            true,
            true,
            true,
        )];
        let app = resolve_for_taskbar(
            &cfg,
            &tb1,
            ShellOverlayState::None,
            null_mut(),
            true,
            &rule_w,
        );
        assert_eq!(app.mode, TaskbarMode::Opaque);
        assert_eq!(app.color.r, 0x1E);

        // Start overlay beats everything
        let app = resolve_for_taskbar(
            &cfg,
            &tb1,
            ShellOverlayState::StartOpened,
            mon(1),
            true,
            &rule_w,
        );
        assert_eq!(app.mode, TaskbarMode::Blur);
        assert_eq!(app.color.r, 0x03);
    }

    #[test]
    fn per_monitor_isolation_and_overrides() {
        let toml = r##"
[general]
per_monitor_states = true

[states.default]
mode = "clear"

[states.maximized]
enabled = true
mode = "acrylic"
color = "#121218"
opacity = 0.8

[monitors.secondary]
enabled = true
default = { mode = "blur", color = "#202020", opacity = 0.5 }
maximized = { mode = "opaque", color = "#303030" }

[monitors.display3]
enabled = false
"##;
        let cfg = Config::from_toml_str(toml).unwrap();
        let tb1 = taskbar(1, true, "display1");
        let tb2 = taskbar(2, false, "display2");
        let tb3 = taskbar(3, false, "display3");

        // Maximized window only on monitor 2
        let wins = [win(2, "chrome.exe", "chrome", "tab", true, true, false)];

        // Primary stays clear (no maximized window on mon 1)
        let a1 = resolve_for_taskbar(
            &cfg,
            &tb1,
            ShellOverlayState::None,
            null_mut(),
            false,
            &wins,
        );
        assert_eq!(a1.mode, TaskbarMode::Clear);

        // Secondary gets secondary maximized override
        let a2 = resolve_for_taskbar(
            &cfg,
            &tb2,
            ShellOverlayState::None,
            null_mut(),
            false,
            &wins,
        );
        assert_eq!(a2.mode, TaskbarMode::Opaque);
        assert_eq!(a2.color.r, 0x30);

        // Secondary with no maximized windows gets secondary default override
        let a2_def =
            resolve_for_taskbar(&cfg, &tb2, ShellOverlayState::None, null_mut(), false, &[]);
        assert_eq!(a2_def.mode, TaskbarMode::Blur);

        // Disabled monitor always stays Normal even if Start opens
        let a3 = resolve_for_taskbar(
            &cfg,
            &tb3,
            ShellOverlayState::StartOpened,
            mon(3),
            false,
            &wins,
        );
        assert_eq!(a3.mode, TaskbarMode::Normal);

        // Start opened on mon 1 does NOT affect mon 2 when per_monitor_states = true
        let a2_start = resolve_for_taskbar(
            &cfg,
            &tb2,
            ShellOverlayState::StartOpened,
            mon(1),
            false,
            &[],
        );
        assert_eq!(a2_start.mode, TaskbarMode::Blur);
    }

    #[test]
    fn rule_conditions_and_monitor_filters() {
        let toml = r##"
[[rules]]
process = "chrome.exe"
title_contains = "youtube"
when = "visible"
monitors = ["secondary"]
mode = "opaque"
color = "#AA0000"

[[rules]]
process = "chrome.exe"
when = "focused_or_maximized"
mode = "blur"
color = "#00BB00"
"##;
        let cfg = Config::from_toml_str(toml).unwrap();
        let tb1 = taskbar(1, true, "display1");
        let tb2 = taskbar(2, false, "display2");

        let yt_on_1 = [win(
            1,
            "chrome.exe",
            "chrome",
            "youtube - music",
            false,
            false,
            false,
        )];
        let yt_on_2 = [win(
            2,
            "chrome.exe",
            "chrome",
            "youtube - music",
            false,
            false,
            false,
        )];

        // Rule 1 restricted to secondary, rule 2 requires focused/maximized -> falls back to default
        let a1 = resolve_for_taskbar(
            &cfg,
            &tb1,
            ShellOverlayState::None,
            null_mut(),
            false,
            &yt_on_1,
        );
        assert_eq!(a1.mode, TaskbarMode::Clear);

        // On secondary, rule 1 matches visible youtube tab
        let a2 = resolve_for_taskbar(
            &cfg,
            &tb2,
            ShellOverlayState::None,
            null_mut(),
            false,
            &yt_on_2,
        );
        assert_eq!(a2.mode, TaskbarMode::Opaque);
        assert_eq!(a2.color.r, 0xAA);

        // Default config sanity
        let def_cfg = Config::from_toml_str(DEFAULT_CONFIG_TOML).unwrap();
        let a_def = resolve_for_taskbar(
            &def_cfg,
            &tb1,
            ShellOverlayState::None,
            null_mut(),
            false,
            &[],
        );
        assert_eq!(a_def.mode, TaskbarMode::Clear);
    }

    #[test]
    fn events_matter_only_when_a_full_scan_would_answer_differently() {
        use crate::test_windows::{enter_private_desktop, window};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DestroyWindow, SetWindowPos, ShowWindow, SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE,
            SW_MAXIMIZE, SW_RESTORE, SW_SHOWNA,
        };
        enter_private_desktop("gate");
        let cfg = Config::from_toml_str(DEFAULT_CONFIG_TOML).unwrap();
        let hwnd = window(0);
        let tool = window(WS_EX_TOOLWINDOW);
        let mut det = StateDetector::new();
        assert!(det.event_matters(&cfg, hwnd, false), "nothing scanned yet");
        det.evaluate_all(&cfg, &[]);

        unsafe {
            assert!(!det.event_matters(&cfg, hwnd, false));
            SetWindowPos(
                hwnd,
                null_mut(),
                50,
                50,
                400,
                300,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            assert!(
                !det.event_matters(&cfg, hwnd, false),
                "a move is not a change"
            );
            ShowWindow(tool, SW_MAXIMIZE);
            assert!(
                !det.event_matters(&cfg, tool, false),
                "tool windows never count"
            );

            ShowWindow(hwnd, SW_MAXIMIZE);
            assert!(det.event_matters(&cfg, hwnd, false));
            det.evaluate_all(&cfg, &[]);
            assert!(
                !det.event_matters(&cfg, hwnd, false),
                "already accounted for"
            );
            assert!(det.event_matters(&cfg, hwnd, true), "it may be cloaked now");

            ShowWindow(hwnd, SW_HIDE);
            assert!(det.event_matters(&cfg, hwnd, false));
            det.evaluate_all(&cfg, &[]);
            ShowWindow(hwnd, SW_SHOWNA);
            assert!(det.event_matters(&cfg, hwnd, false));
            det.evaluate_all(&cfg, &[]);
            ShowWindow(hwnd, SW_RESTORE);
            assert!(det.event_matters(&cfg, hwnd, false));
            ShowWindow(hwnd, SW_MAXIMIZE);
            det.evaluate_all(&cfg, &[]);
            DestroyWindow(hwnd);
            assert!(det.event_matters(&cfg, hwnd, false));
            det.clear_cache();
            assert!(det.event_matters(&cfg, tool, false), "cache was dropped");
            DestroyWindow(tool);
        }
    }

    #[test]
    fn title_rules_and_recycled_windows_are_never_answered_from_cache() {
        use crate::test_windows::{enter_private_desktop, window};
        enter_private_desktop("titles");
        let cfg = Config::from_toml_str(
            "[[rules]]\ntitle_contains = \"x\"\nwhen = \"visible\"\nmode = \"blur\"\n",
        )
        .unwrap();
        let hwnd = window(0);
        let mut det = StateDetector::new();
        det.evaluate_all(&cfg, &[]);
        assert!(det.event_matters(&cfg, hwnd, false));

        // Same handle, but the cached name belongs to a process that is gone.
        det.process_cache
            .insert(hwnd as isize, (u32::MAX, "gone.exe".to_string()));
        assert_ne!(det.process_name_lower(hwnd), "gone.exe");
        det.forget(hwnd);
        assert!(!det.process_cache.contains_key(&(hwnd as isize)));
    }
}
