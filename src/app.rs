use crate::accent::{
    discover_taskbars, preset_appearance, query_system_accent_rgb, restore_taskbar_hwnd,
    TaskbarAnimator, TaskbarInfo,
};
use crate::config::{Config, ProcessPriority, Rgba, TaskbarMode};
use crate::detector::{get_window_pid, StateDetector};
use crate::hooks::LocationHooks;
use crate::tray::{
    is_autostart_enabled, open_file_in_editor, set_autostart, to_wide_null, TrayIcon, CMD_EXIT,
    CMD_MODE_ACRYLIC, CMD_MODE_BLUR, CMD_MODE_CLEAR, CMD_MODE_DYNAMIC, CMD_MODE_NORMAL,
    CMD_MODE_OPAQUE, CMD_OPEN_CONFIG, CMD_RELOAD_CONFIG, CMD_TOGGLE_AUTOSTART,
    CMD_TOGGLE_MAXIMIZED, CMD_TOGGLE_TRANSITIONS, WM_TRAY_ICON,
};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM};
use windows_sys::Win32::Storage::FileSystem::{
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Power::{
    RegisterPowerSettingNotification, UnregisterPowerSettingNotification, HPOWERNOTIFY,
};

// {E00958C0-C213-4ACE-AC77-FECCED2EEEA5} — Windows Battery Saver status change notification.
const GUID_POWER_SAVING_STATUS: GUID = GUID {
    data1: 0xE009_58C0,
    data2: 0xC213,
    data3: 0x4ACE,
    data4: [0xAC, 0x77, 0xFE, 0xCC, 0xED, 0x2E, 0xEE, 0xA5],
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentThread, OpenProcess, SetEvent, SetPriorityClass,
    SetThreadPriority, WaitForMultipleObjects, WaitForSingleObject, BELOW_NORMAL_PRIORITY_CLASS,
    IDLE_PRIORITY_CLASS, INFINITE, NORMAL_PRIORITY_CLASS, PROCESS_SYNCHRONIZE,
    THREAD_PRIORITY_HIGHEST, THREAD_PRIORITY_NORMAL,
};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetMessageW,
    GetWindowLongW, IsWindow, KillTimer, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SetTimer, TranslateMessage, CHILDID_SELF, DEVICE_NOTIFY_WINDOW_HANDLE,
    EVENT_OBJECT_CLOAKED, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE,
    EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, GWL_STYLE,
    MSG, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_CLOSE,
    WM_COMMAND, WM_DESTROY, WM_DISPLAYCHANGE, WM_DWMCOLORIZATIONCOLORCHANGED, WM_ENDSESSION,
    WM_LBUTTONDBLCLK, WM_POWERBROADCAST, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_SETTINGCHANGE,
    WM_THEMECHANGED, WM_TIMER, WNDCLASSW, WS_CHILD, WS_POPUP,
};

pub const APP_WINDOW_CLASS: &str = "GlassBar_ControlWindow_Class";

pub const WM_IPC_RELOAD: u32 = WM_APP + 40;
pub const WM_IPC_QUIT: u32 = WM_APP + 41;
pub const WM_IPC_SET_PRESET: u32 = WM_APP + 42;
const WM_CONFIG_FILE_CHANGED: u32 = WM_APP + 43;
/// Posted to ourselves when an event arrived while the state was busy.
const WM_REEVALUATE: u32 = WM_APP + 44;

const TIMER_DEBOUNCE: usize = 1;
const TIMER_KEEPALIVE: usize = 2;
const TIMER_ANIMATION: usize = 3;
const TIMER_BURST: usize = 4;

thread_local! {
    static APP_STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
    static APP_HWND: Cell<HWND> = const { Cell::new(null_mut()) };
}

struct AppState {
    hwnd: HWND,
    config_path: PathBuf,
    custom_config: bool,
    config: Config,
    taskbars: Vec<TaskbarInfo>,
    detector: StateDetector,
    animator: TaskbarAnimator,
    tray: Option<TrayIcon>,
    system_accent_rgb: Rgba,
    override_mode: Option<TaskbarMode>,
    wm_taskbar_created: u32,
    debounce_pending: bool,
    last_eval_at: Instant,
    animation_timer_active: bool,
    burst_remaining: u8,
    hooks: Vec<HWINEVENTHOOK>,
    location_hooks: LocationHooks,
    /// An event was judged irrelevant since the last scan.
    unverified: bool,
    power_notify: HPOWERNOTIFY,
    watcher_stop: Option<Arc<StopSignal>>,
    restored: bool,
}

impl AppState {
    fn apply_process_priority(&self) {
        // At plain below-normal the taskbar stops reacting for as long as other programs keep
        // every core busy. Lifting only this thread puts it level with an ordinary program's
        // (base priority 8), never above one, for the fraction of a millisecond it needs.
        let (class, thread) = match self.config.general.priority {
            ProcessPriority::Normal => (NORMAL_PRIORITY_CLASS, THREAD_PRIORITY_NORMAL),
            ProcessPriority::BelowNormal => (BELOW_NORMAL_PRIORITY_CLASS, THREAD_PRIORITY_HIGHEST),
            ProcessPriority::Idle => (IDLE_PRIORITY_CLASS, THREAD_PRIORITY_NORMAL),
        };
        unsafe {
            SetPriorityClass(GetCurrentProcess(), class);
            SetThreadPriority(GetCurrentThread(), thread);
        }
    }

    fn refresh_taskbars(&mut self) {
        self.taskbars = discover_taskbars();
        self.animator.clear();
        self.sync_animation_timer(false);
    }

    fn setup_timers(&self) {
        unsafe {
            KillTimer(self.hwnd, TIMER_KEEPALIVE);
            if self.config.general.keepalive_ms > 0 {
                SetTimer(
                    self.hwnd,
                    TIMER_KEEPALIVE,
                    self.config.general.keepalive_ms.max(50),
                    None,
                );
            }
        }
    }

    /// With the keepalive off or slow, events are what repairs a taskbar Explorer has reset,
    /// so keep listening to and acting on all of them.
    fn has_safety_net(&self) -> bool {
        (1..=1000).contains(&self.config.general.keepalive_ms)
    }

    /// Scan everything if an event was skipped, or a muted window changed, since the last scan.
    /// Some changes raise no event of their own, such as a window's opacity or style.
    fn verify_skipped_events(&mut self) -> bool {
        let muted_change = self
            .location_hooks
            .muted_windows()
            .any(|h| self.detector.event_matters(&self.config, h, false));
        if !self.unverified && !muted_change {
            return false;
        }
        self.location_hooks.resync();
        self.evaluate_and_apply();
        true
    }

    fn setup_location_hooks(&mut self) {
        let desktop_wide = !self.has_safety_net();
        self.location_hooks.configure(desktop_wide);
    }

    /// Only the maximized flag of a window matters: no rules, no fullscreen tracking.
    fn only_maximized_matters(&self) -> bool {
        self.config.rules.is_empty() && !self.config.fullscreen.enabled
    }

    fn on_window_event(&mut self, event: u32, hwnd: HWND, event_thread: u32) {
        match event {
            EVENT_OBJECT_DESTROY => {
                self.detector.forget(hwnd);
                self.location_hooks.forget(hwnd);
            }
            EVENT_SYSTEM_MOVESIZESTART => {
                self.location_hooks.begin_move(hwnd);
                self.location_hooks
                    .mute_if_irrelevant(hwnd, self.only_maximized_matters());
                return;
            }
            EVENT_SYSTEM_MOVESIZEEND => self.location_hooks.end_move(),
            EVENT_SYSTEM_FOREGROUND => {
                // Also recovers if a drag ended without telling us.
                self.location_hooks.end_move();
                self.location_hooks.track(hwnd, Some(event_thread));
            }
            EVENT_OBJECT_SHOW => self.location_hooks.track(hwnd, Some(event_thread)),
            EVENT_OBJECT_LOCATIONCHANGE if self.location_hooks.is_unknown(hwnd) => {
                self.location_hooks.track(hwnd, Some(event_thread));
                // Switching hooks discards events already queued for the old one.
                self.unverified = true;
            }
            EVENT_OBJECT_UNCLOAKED | EVENT_SYSTEM_MINIMIZEEND => {
                self.location_hooks.track(hwnd, None);
            }
            _ => {}
        }

        // Hooks are updated above before any window is read, so nothing slips in between.
        if self.event_matters(event, hwnd) {
            self.schedule_eval();
        } else {
            self.unverified = true;
        }
        if event == EVENT_OBJECT_LOCATIONCHANGE {
            self.location_hooks
                .mute_if_irrelevant(hwnd, self.only_maximized_matters());
        }
    }

    fn event_matters(&self, event: u32, hwnd: HWND) -> bool {
        let quiet_kind = match event {
            EVENT_OBJECT_LOCATIONCHANGE => true,
            EVENT_OBJECT_SHOW
            | EVENT_OBJECT_HIDE
            | EVENT_OBJECT_DESTROY
            | EVENT_OBJECT_CLOAKED
            | EVENT_OBJECT_UNCLOAKED => self.has_safety_net(),
            _ => false,
        };
        if !quiet_kind || self.taskbars.is_empty() || self.taskbars.iter().any(|tb| tb.hwnd == hwnd)
        {
            return true;
        }
        let cloak_changed = event == EVENT_OBJECT_CLOAKED || event == EVENT_OBJECT_UNCLOAKED;
        self.detector
            .event_matters(&self.config, hwnd, cloak_changed)
    }

    fn sync_config_watcher(&mut self, enable: bool) {
        if enable {
            if self.watcher_stop.is_none() {
                if let Some(stop) = StopSignal::new().map(Arc::new) {
                    spawn_config_watcher(self.hwnd, self.config_path.clone(), Arc::clone(&stop));
                    self.watcher_stop = Some(stop);
                }
            }
        } else if let Some(stop) = self.watcher_stop.take() {
            stop.raise();
        }
    }

    fn schedule_eval(&mut self) {
        // Leading-edge evaluation: if idle past debounce window, apply IMMEDIATELY (0ms lag)!
        // Follow-up events in the same burst coalesce into a single trailing timer tick.
        let elapsed_ms = self.last_eval_at.elapsed().as_millis() as u32;
        if !self.debounce_pending && elapsed_ms >= self.config.general.debounce_ms {
            self.evaluate_and_apply();
            // Stamp AFTER the work so slow evaluations never starve the message loop.
            self.last_eval_at = Instant::now();
            self.start_burst_guard();
            return;
        }
        if self.debounce_pending {
            return;
        }
        self.debounce_pending = true;
        unsafe {
            SetTimer(
                self.hwnd,
                TIMER_DEBOUNCE,
                self.config.general.debounce_ms,
                None,
            );
        }
    }

    fn start_burst_guard(&mut self) {
        // One quick pass, then three spread out, in case Explorer restyles the taskbar in
        // response to the same change.
        self.burst_remaining = 4;
        unsafe {
            SetTimer(self.hwnd, TIMER_BURST, 15, None);
        }
    }

    fn evaluate_and_apply(&mut self) {
        self.unverified = false;
        if self.taskbars.is_empty()
            || self
                .taskbars
                .iter()
                .any(|tb| unsafe { IsWindow(tb.hwnd) == 0 })
        {
            self.refresh_taskbars();
        }
        if self.taskbars.is_empty() {
            return;
        }

        let enable_transitions = self.config.transitions.enabled;
        let duration_ms = self.config.transitions.duration_ms;
        let frame_ms = frame_interval_ms(self.config.transitions.fps);
        let accent_rgb = self.system_accent_rgb;

        let mut animating = false;

        if let Some(override_mode) = self.override_mode {
            let app = preset_appearance(override_mode);
            for tb in &self.taskbars {
                if self.animator.set_target(
                    tb.hwnd,
                    app,
                    enable_transitions,
                    duration_ms,
                    frame_ms,
                    accent_rgb,
                ) {
                    animating = true;
                }
            }
        } else {
            let targets = self.detector.evaluate_all(&self.config, &self.taskbars);
            for (tb_hwnd, app) in targets {
                if self.animator.set_target(
                    tb_hwnd,
                    app,
                    enable_transitions,
                    duration_ms,
                    frame_ms,
                    accent_rgb,
                ) {
                    animating = true;
                }
            }
        }

        self.sync_animation_timer(animating);
    }

    fn tick_animation(&mut self) {
        let still_running = self.animator.tick(self.system_accent_rgb);
        self.sync_animation_timer(still_running);
    }

    fn sync_animation_timer(&mut self, should_run: bool) {
        if should_run && !self.animation_timer_active {
            let interval = frame_interval_ms(self.config.transitions.fps);
            unsafe {
                SetTimer(self.hwnd, TIMER_ANIMATION, interval, None);
            }
            self.animation_timer_active = true;
        } else if !should_run && self.animation_timer_active {
            unsafe {
                KillTimer(self.hwnd, TIMER_ANIMATION);
            }
            self.animation_timer_active = false;
        }
    }

    fn reload_config(&mut self) {
        match Config::load_or_create(&self.config_path) {
            Ok(new_cfg) => {
                let want_tray = new_cfg.general.show_tray_icon;
                let want_watch = new_cfg.general.hot_reload;
                self.config = new_cfg;
                self.detector.clear_cache();
                self.apply_process_priority();
                self.setup_timers();
                self.setup_location_hooks();
                self.sync_tray_visibility(want_tray);
                self.sync_config_watcher(want_watch);
                if !self.config.transitions.enabled || self.config.transitions.duration_ms == 0 {
                    self.animator.finish_all(self.system_accent_rgb);
                    self.sync_animation_timer(false);
                }
                self.update_tray_tooltip();
                self.evaluate_and_apply();
                self.start_burst_guard();
            }
            Err(err) => {
                // Keep previous valid config running without crashing!
                if let Some(ref tray) = self.tray {
                    let msg = format!("GlassBar (config error: {})", truncate_str(&err, 70));
                    tray.update_tooltip(&msg);
                }
            }
        }
    }

    fn sync_tray_visibility(&mut self, show: bool) {
        if show && self.tray.is_none() {
            let mut tray = TrayIcon::new(self.hwnd);
            tray.install(&self.tooltip_text());
            self.tray = Some(tray);
        } else if !show && self.tray.is_some() {
            self.tray = None;
        }
    }

    fn tooltip_text(&self) -> String {
        match self.override_mode {
            None => format!(
                "GlassBar — Dynamic (default: {})",
                self.config.default.mode.as_str()
            ),
            Some(m) => format!("GlassBar — Override: {}", m.as_str()),
        }
    }

    fn update_tray_tooltip(&self) {
        if let Some(ref tray) = self.tray {
            tray.update_tooltip(&self.tooltip_text());
        }
    }

    fn set_override(&mut self, mode: Option<TaskbarMode>) {
        self.override_mode = mode;
        self.update_tray_tooltip();
        self.evaluate_and_apply();
        self.start_burst_guard();
    }

    fn cleanup_and_restore(&mut self) {
        if self.restored {
            return;
        }
        self.restored = true;
        if let Some(stop) = self.watcher_stop.take() {
            stop.raise();
        }

        unsafe {
            KillTimer(self.hwnd, TIMER_DEBOUNCE);
            KillTimer(self.hwnd, TIMER_KEEPALIVE);
            KillTimer(self.hwnd, TIMER_ANIMATION);
            KillTimer(self.hwnd, TIMER_BURST);
            for hook in self.hooks.drain(..) {
                if !hook.is_null() {
                    UnhookWinEvent(hook);
                }
            }
            self.location_hooks.release();
            if self.power_notify != 0 {
                UnregisterPowerSettingNotification(self.power_notify);
                self.power_notify = 0;
            }
        }

        self.tray = None;

        if self.config.general.restore_on_exit {
            for tb in &self.taskbars {
                restore_taskbar_hwnd(tb.hwnd);
            }
        }
    }
}

/// Timer period for the requested frame rate.
///
/// Window timers fire on the first 15.625 ms system tick at or after their period, so asking
/// for 16 ms often waits two ticks and halves the frame rate. Ask for just under a whole
/// number of ticks instead.
fn frame_interval_ms(fps: u32) -> u32 {
    const TICK_MS: f32 = 15.625;
    let ticks = (1000.0 / fps.max(1) as f32 / TICK_MS).round().max(1.0);
    (ticks * TICK_MS) as u32
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(3)).collect();
        out.push_str("...");
        out
    }
}

/// Send an IPC message to an already-running GlassBar instance.
pub fn send_ipc_to_running(msg: u32, wparam: usize) -> bool {
    let cls = to_wide_null(APP_WINDOW_CLASS);
    unsafe {
        let hwnd = FindWindowW(cls.as_ptr(), null());
        if hwnd.is_null() {
            return false;
        }
        PostMessageW(hwnd, msg, wparam, 0) != 0
    }
}

/// Signal a running GlassBar instance to exit and wait up to `timeout_ms` for it to terminate.
pub fn quit_running_instance(timeout_ms: u32) -> bool {
    let cls = to_wide_null(APP_WINDOW_CLASS);
    unsafe {
        let hwnd = FindWindowW(cls.as_ptr(), null());
        if hwnd.is_null() {
            return false;
        }
        let pid = get_window_pid(hwnd);
        let proc_handle = if pid != 0 {
            OpenProcess(PROCESS_SYNCHRONIZE, 0, pid)
        } else {
            null_mut()
        };
        let posted = PostMessageW(hwnd, WM_IPC_QUIT, 0, 0) != 0;
        if !proc_handle.is_null() {
            if posted {
                WaitForSingleObject(proc_handle, timeout_ms);
            }
            CloseHandle(proc_handle);
        }
        posted
    }
}

pub fn encode_preset_wparam(mode: Option<TaskbarMode>) -> usize {
    match mode {
        None => 0,
        Some(TaskbarMode::Clear) => 1,
        Some(TaskbarMode::Blur) => 2,
        Some(TaskbarMode::Acrylic) => 3,
        Some(TaskbarMode::Opaque) => 4,
        Some(TaskbarMode::Normal) => 5,
    }
}

fn decode_preset_wparam(w: usize) -> Option<TaskbarMode> {
    match w {
        1 => Some(TaskbarMode::Clear),
        2 => Some(TaskbarMode::Blur),
        3 => Some(TaskbarMode::Acrylic),
        4 => Some(TaskbarMode::Opaque),
        5 => Some(TaskbarMode::Normal),
        _ => None,
    }
}

/// Main event loop for GlassBar.
pub fn run(
    config_path: PathBuf,
    custom_config: bool,
    config: Config,
    initial_override: Option<TaskbarMode>,
) -> Result<(), String> {
    unsafe {
        let hinstance = GetModuleHandleW(null());
        let cls_name = to_wide_null(APP_WINDOW_CLASS);

        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: cls_name.as_ptr(),
        };

        if RegisterClassW(&wc) == 0 {
            return Err("failed to register hidden control window class".to_string());
        }

        // Top-level hidden window (NOT HWND_MESSAGE!) so we receive TaskbarCreated,
        // WM_DISPLAYCHANGE, WM_DWMCOLORIZATIONCOLORCHANGED, WM_POWERBROADCAST,
        // WM_SETTINGCHANGE, WM_THEMECHANGED, and WM_ENDSESSION.
        let hwnd = CreateWindowExW(
            0,
            cls_name.as_ptr(),
            cls_name.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );

        if hwnd.is_null() {
            return Err("failed to create control window".to_string());
        }

        let wm_taskbar_created = RegisterWindowMessageW(to_wide_null("TaskbarCreated").as_ptr());
        let hooks = install_win_event_hooks();
        let power_notify = RegisterPowerSettingNotification(
            hwnd,
            &GUID_POWER_SAVING_STATUS,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        );

        let hot_reload = config.general.hot_reload;
        let mut state = AppState {
            hwnd,
            config_path,
            custom_config,
            config,
            taskbars: discover_taskbars(),
            detector: StateDetector::new(),
            animator: TaskbarAnimator::new(),
            tray: None,
            system_accent_rgb: query_system_accent_rgb(),
            override_mode: initial_override,
            wm_taskbar_created,
            debounce_pending: false,
            last_eval_at: Instant::now() - Duration::from_secs(1),
            animation_timer_active: false,
            burst_remaining: 0,
            hooks,
            location_hooks: LocationHooks::new(win_event_proc),
            unverified: false,
            power_notify,
            watcher_stop: None,
            restored: false,
        };

        state.sync_config_watcher(hot_reload);
        state.apply_process_priority();
        state.setup_timers();
        state.setup_location_hooks();
        APP_HWND.set(hwnd);
        state.evaluate_and_apply();
        state.start_burst_guard();

        // After the first styling: this waits for Explorer, which can be slow at sign-in.
        state.sync_tray_visibility(state.config.general.show_tray_icon);

        APP_STATE.with(|cell| {
            *cell.borrow_mut() = Some(state);
        });

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        APP_STATE.with(|cell| {
            if let Some(mut st) = cell.borrow_mut().take() {
                st.cleanup_and_restore();
            }
        });
    }

    Ok(())
}

/// Out-of-context WinEvent hooks: zero DLL injection, zero impact on taskbar apps.
unsafe fn install_win_event_hooks() -> Vec<HWINEVENTHOOK> {
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    let ranges = [
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
        (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
    ];

    let mut hooks = Vec::with_capacity(ranges.len());
    for (min, max) in ranges {
        let h = SetWinEventHook(min, max, null_mut(), Some(win_event_proc), 0, 0, flags);
        if !h.is_null() {
            hooks.push(h);
        }
    }
    hooks
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    event_thread: u32,
    _event_time: u32,
) {
    // Strictly ignore non-window sub-object events (like caret/cursor/child controls)
    // to keep CPU overhead near 0.00%.
    if hwnd.is_null() || id_object != OBJID_WINDOW || id_child != CHILDID_SELF as i32 {
        return;
    }

    if event == EVENT_OBJECT_LOCATIONCHANGE
        || event == EVENT_OBJECT_SHOW
        || event == EVENT_OBJECT_HIDE
    {
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if (style & WS_CHILD) != 0 {
            return;
        }
    }

    APP_STATE.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(ref mut st) = *guard {
                st.on_window_event(event, hwnd, event_thread);
            }
        } else {
            PostMessageW(APP_HWND.get(), WM_REEVALUATE, 0, 0);
        }
    });
}

enum DeferredAction {
    None,
    DestroyWindow,
    OpenConfig(PathBuf),
    ShowTrayMenu {
        override_mode: Option<TaskbarMode>,
        maximized_enabled: bool,
        transitions_enabled: bool,
        autostart_enabled: bool,
    },
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_DESTROY {
        APP_STATE.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                if let Some(ref mut st) = *guard {
                    st.cleanup_and_restore();
                }
            }
        });
        PostQuitMessage(0);
        return 0;
    }

    let mut deferred = DeferredAction::None;

    let handled = APP_STATE.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else {
            return None;
        };
        let st = guard.as_mut()?;

        if st.wm_taskbar_created != 0 && msg == st.wm_taskbar_created {
            // Explorer restarted: re-discover taskbars & re-install tray icon!
            st.refresh_taskbars();
            let tip = st.tooltip_text();
            if let Some(ref mut tray) = st.tray {
                tray.install(&tip);
            }
            st.evaluate_and_apply();
            st.start_burst_guard();
            return Some(0);
        }

        match msg {
            WM_TIMER => {
                match wparam {
                    TIMER_DEBOUNCE => {
                        KillTimer(hwnd, TIMER_DEBOUNCE);
                        st.debounce_pending = false;
                        st.evaluate_and_apply();
                        st.last_eval_at = Instant::now();
                        st.start_burst_guard();
                    }
                    TIMER_ANIMATION => {
                        st.tick_animation();
                    }
                    TIMER_BURST => {
                        if !st.animator.reassert_all(&st.taskbars, st.system_accent_rgb) {
                            st.refresh_taskbars();
                            st.evaluate_and_apply();
                        }
                        if st.detector.foreground_moved() {
                            st.evaluate_and_apply();
                        }
                        if st.burst_remaining == 4 {
                            SetTimer(hwnd, TIMER_BURST, 80, None);
                        }
                        if st.burst_remaining <= 1 {
                            st.burst_remaining = 0;
                            KillTimer(hwnd, TIMER_BURST);
                        } else {
                            st.burst_remaining -= 1;
                        }
                    }
                    TIMER_KEEPALIVE => {
                        // Cheap pass when idle: no window scan, just re-assert cached accent.
                        if st.verify_skipped_events() {
                            // The scan re-asserted it already.
                        } else if !st.animator.reassert_all(&st.taskbars, st.system_accent_rgb) {
                            st.refresh_taskbars();
                            st.evaluate_and_apply();
                        }
                    }
                    _ => {}
                }
                Some(0)
            }
            WM_DISPLAYCHANGE => {
                st.detector.clear_cache();
                st.refresh_taskbars();
                st.evaluate_and_apply();
                st.start_burst_guard();
                Some(0)
            }
            WM_DWMCOLORIZATIONCOLORCHANGED | WM_SETTINGCHANGE | WM_THEMECHANGED => {
                st.system_accent_rgb = query_system_accent_rgb();
                st.schedule_eval();
                Some(0)
            }
            WM_POWERBROADCAST => {
                st.schedule_eval();
                Some(1)
            }
            WM_REEVALUATE => {
                // The missed event may have been a new or destroyed window.
                st.location_hooks.end_move();
                st.unverified = true;
                st.verify_skipped_events();
                Some(0)
            }
            WM_CONFIG_FILE_CHANGED | WM_IPC_RELOAD => {
                st.reload_config();
                Some(0)
            }
            WM_IPC_SET_PRESET => {
                st.set_override(decode_preset_wparam(wparam));
                Some(0)
            }
            WM_IPC_QUIT => {
                st.cleanup_and_restore();
                deferred = DeferredAction::DestroyWindow;
                Some(0)
            }
            WM_TRAY_ICON => {
                let mouse_msg = (lparam & 0xFFFF) as u32;
                if mouse_msg == WM_RBUTTONUP {
                    deferred = DeferredAction::ShowTrayMenu {
                        override_mode: st.override_mode,
                        maximized_enabled: st.config.maximized.enabled,
                        transitions_enabled: st.config.transitions.enabled,
                        autostart_enabled: is_autostart_enabled(),
                    };
                } else if mouse_msg == WM_LBUTTONDBLCLK {
                    deferred = DeferredAction::OpenConfig(st.config_path.clone());
                }
                Some(0)
            }
            WM_COMMAND => {
                let cmd = (wparam & 0xFFFF) as u16;
                match cmd {
                    CMD_MODE_DYNAMIC => st.set_override(None),
                    CMD_MODE_CLEAR => st.set_override(Some(TaskbarMode::Clear)),
                    CMD_MODE_BLUR => st.set_override(Some(TaskbarMode::Blur)),
                    CMD_MODE_ACRYLIC => st.set_override(Some(TaskbarMode::Acrylic)),
                    CMD_MODE_OPAQUE => st.set_override(Some(TaskbarMode::Opaque)),
                    CMD_MODE_NORMAL => st.set_override(Some(TaskbarMode::Normal)),
                    CMD_TOGGLE_MAXIMIZED => {
                        st.config.maximized.enabled = !st.config.maximized.enabled;
                        st.evaluate_and_apply();
                    }
                    CMD_TOGGLE_TRANSITIONS => {
                        st.config.transitions.enabled = !st.config.transitions.enabled;
                        if !st.config.transitions.enabled {
                            st.animator.finish_all(st.system_accent_rgb);
                            st.sync_animation_timer(false);
                        }
                    }
                    CMD_OPEN_CONFIG => {
                        deferred = DeferredAction::OpenConfig(st.config_path.clone());
                    }
                    CMD_RELOAD_CONFIG => {
                        st.reload_config();
                    }
                    CMD_TOGGLE_AUTOSTART => {
                        let currently = is_autostart_enabled();
                        let custom = if st.custom_config {
                            Some(st.config_path.as_path())
                        } else {
                            None
                        };
                        let _ = set_autostart(!currently, custom);
                    }
                    CMD_EXIT => {
                        st.cleanup_and_restore();
                        deferred = DeferredAction::DestroyWindow;
                    }
                    _ => {}
                }
                Some(0)
            }
            WM_QUERYENDSESSION => Some(1),
            WM_ENDSESSION => {
                if wparam != 0 {
                    st.cleanup_and_restore();
                }
                Some(0)
            }
            WM_CLOSE => {
                st.cleanup_and_restore();
                deferred = DeferredAction::DestroyWindow;
                Some(0)
            }
            _ => None,
        }
    });

    // Execute re-entrant Win32 calls AFTER releasing the APP_STATE RefCell borrow.
    match deferred {
        DeferredAction::None => {}
        DeferredAction::DestroyWindow => {
            DestroyWindow(hwnd);
        }
        DeferredAction::OpenConfig(path) => {
            open_file_in_editor(&path);
        }
        DeferredAction::ShowTrayMenu {
            override_mode,
            maximized_enabled,
            transitions_enabled,
            autostart_enabled,
        } => {
            TrayIcon::show_context_menu(
                hwnd,
                override_mode,
                maximized_enabled,
                transitions_enabled,
                autostart_enabled,
            );
        }
    }

    match handled {
        Some(res) => res,
        None => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Wakes the config watcher when it should end, so it never has to poll for that.
struct StopSignal(isize);

impl StopSignal {
    fn new() -> Option<Self> {
        let handle = unsafe { CreateEventW(null(), 1, 0, null()) };
        (!handle.is_null()).then_some(Self(handle as isize))
    }

    fn raise(&self) {
        unsafe {
            SetEvent(self.0 as _);
        }
    }

    /// Wait up to `timeout_ms`; true once raised.
    fn wait(&self, timeout_ms: u32) -> bool {
        unsafe { WaitForSingleObject(self.0 as _, timeout_ms) == WAIT_OBJECT_0 }
    }
}

impl Drop for StopSignal {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0 as _);
        }
    }
}

/// Kernel-wait directory watcher (0% CPU while idle) that posts `WM_CONFIG_FILE_CHANGED`
/// whenever `glassbar.toml` is modified and saved.
fn spawn_config_watcher(hwnd: HWND, config_path: PathBuf, stop: Arc<StopSignal>) {
    let hwnd_val = hwnd as isize;
    let dir = match config_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };

    std::thread::Builder::new()
        .name("glassbar-cfg-watch".to_string())
        .spawn(move || {
            let dir_wide = to_wide_null(&dir.to_string_lossy());
            let mut last_sig = file_signature(&config_path);

            unsafe {
                let handle = FindFirstChangeNotificationW(
                    dir_wide.as_ptr(),
                    0,
                    FILE_NOTIFY_CHANGE_LAST_WRITE
                        | FILE_NOTIFY_CHANGE_FILE_NAME
                        | FILE_NOTIFY_CHANGE_SIZE,
                );
                if handle.is_null() || handle as isize == -1 {
                    return;
                }

                let handles = [handle as _, stop.0 as _];
                while WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) == WAIT_OBJECT_0 {
                    // Brief settle & retry so atomic editor renames / flushes finish
                    // without ever blocking the Win32 UI thread.
                    let mut new_sig = None;
                    for _ in 0..4 {
                        if stop.wait(50) {
                            break;
                        }
                        let sig = file_signature(&config_path);
                        if sig.is_some() {
                            new_sig = sig;
                            break;
                        }
                    }
                    if new_sig.is_some() && new_sig != last_sig {
                        last_sig = new_sig;
                        PostMessageW(hwnd_val as HWND, WM_CONFIG_FILE_CHANGED, 0, 0);
                    }
                    if FindNextChangeNotification(handle) == 0 {
                        break;
                    }
                }

                FindCloseChangeNotification(handle);
            }
        })
        .ok();
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileSig {
    modified: Option<SystemTime>,
    len: u64,
    hash: u64,
}

fn file_signature(path: &Path) -> Option<FileSig> {
    let meta = std::fs::metadata(path).ok()?;
    let bytes = crate::config::read_config(path).ok()?;
    // FNV-1a 64-bit hash so same-second edits with identical length still trigger hot-reload.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes.as_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    Some(FileSig {
        modified: meta.modified().ok(),
        len: meta.len(),
        hash,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_interval_lands_just_under_a_whole_number_of_ticks() {
        assert_eq!(frame_interval_ms(144), 15);
        assert_eq!(frame_interval_ms(60), 15);
        assert_eq!(frame_interval_ms(30), 31);
        assert_eq!(frame_interval_ms(15), 62);
    }
}
