//! Where GlassBar listens for window moves and resizes.
//!
//! Windows reports every mouse move, caret blink and child-control shift through the same
//! event as a maximize. A desktop-wide hook wakes GlassBar for all of them. Listening only to
//! threads that own real top-level windows skips mouse movement altogether, and a drag that
//! cannot change the taskbar is not listened to until it ends.
use std::collections::HashMap;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, TRUE};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowLongW, GetWindowThreadProcessId, IsWindow, IsWindowVisible, IsZoomed,
    EVENT_OBJECT_LOCATIONCHANGE, GWL_EXSTYLE, GWL_STYLE, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WS_CHILD, WS_EX_TOOLWINDOW,
};

pub type WinEventProc =
    unsafe extern "system" fn(HWINEVENTHOOK, u32, HWND, i32, i32, u32, u32) -> ();

struct ThreadHook {
    hook: HWINEVENTHOOK,
    windows: u32,
}

pub struct LocationHooks {
    callback: WinEventProc,
    /// Desktop-wide hook. When set, nothing is tracked per thread.
    global: HWINEVENTHOOK,
    threads: HashMap<u32, ThreadHook>,
    windows: HashMap<isize, u32>,
    prune_at: usize,
    /// Window inside a move/size loop, and whether its thread is currently muted.
    moving: Option<(HWND, bool)>,
}

impl LocationHooks {
    pub fn new(callback: WinEventProc) -> Self {
        Self {
            callback,
            global: null_mut(),
            threads: HashMap::new(),
            windows: HashMap::new(),
            prune_at: 256,
            moving: None,
        }
    }

    /// Start or switch listening. `desktop_wide` is for setups with no keepalive safety net.
    pub fn configure(&mut self, desktop_wide: bool) {
        if desktop_wide {
            self.go_global();
        } else if !self.global.is_null() || self.threads.is_empty() {
            self.release();
            unsafe {
                EnumWindows(Some(track_cb), self as *mut Self as LPARAM);
            }
        }
    }

    /// Listen to the thread behind `hwnd` if it is a normal top-level window.
    pub fn track(&mut self, hwnd: HWND) {
        if !self.global.is_null() {
            return;
        }
        let tid = unsafe {
            if IsWindowVisible(hwnd) == 0
                || GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CHILD != 0
                || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
            {
                return;
            }
            GetWindowThreadProcessId(hwnd, null_mut())
        };
        if tid == 0 {
            return;
        }
        match self.windows.get(&(hwnd as isize)) {
            Some(&known) if known == tid => return,
            // Windows recycled the handle for a window on another thread.
            Some(_) => self.forget(hwnd),
            None => {}
        }
        if self.windows.len() >= self.prune_at {
            self.prune();
        }
        if !self.threads.contains_key(&tid) {
            let hook = self.install(tid);
            if hook.is_null() {
                // Never go deaf: a window we cannot follow by thread needs the wide hook.
                if unsafe { IsWindow(hwnd) != 0 } {
                    self.go_global();
                }
                return;
            }
            self.threads.insert(tid, ThreadHook { hook, windows: 0 });
        }
        if let Some(t) = self.threads.get_mut(&tid) {
            t.windows += 1;
        }
        self.windows.insert(hwnd as isize, tid);
    }

    /// Stop following a destroyed window, and its thread once no windows are left on it.
    pub fn forget(&mut self, hwnd: HWND) {
        if self.moving.is_some_and(|(h, _)| h == hwnd) {
            self.end_move();
        }
        let Some(tid) = self.windows.remove(&(hwnd as isize)) else {
            return;
        };
        if let Some(t) = self.threads.get_mut(&tid) {
            t.windows -= 1;
            if t.windows == 0 {
                unhook(t.hook);
                self.threads.remove(&tid);
            }
        }
    }

    pub fn begin_move(&mut self, hwnd: HWND) {
        self.end_move();
        self.moving = Some((hwnd, false));
    }

    /// While a restored window is being dragged its position cannot matter, so mute it.
    /// Dragging a maximized window stays audible until the drag has restored it.
    pub fn mute_if_irrelevant(&mut self, hwnd: HWND, only_maximized_matters: bool) {
        if !only_maximized_matters || self.moving != Some((hwnd, false)) {
            return;
        }
        if unsafe { IsZoomed(hwnd) != 0 } {
            return;
        }
        let tid = self.windows.get(&(hwnd as isize)).copied();
        if let Some(t) = tid.and_then(|tid| self.threads.get_mut(&tid)) {
            unhook(t.hook);
            t.hook = null_mut();
            self.moving = Some((hwnd, true));
        }
    }

    /// Listen again. The caller must evaluate afterwards to catch what happened meanwhile.
    pub fn end_move(&mut self) {
        let Some((hwnd, true)) = self.moving.take() else {
            return;
        };
        let Some(tid) = self.windows.get(&(hwnd as isize)).copied() else {
            return;
        };
        let hook = self.install(tid);
        if let Some(t) = self.threads.get_mut(&tid) {
            t.hook = hook;
        }
        if hook.is_null() && unsafe { IsWindow(hwnd) != 0 } {
            self.go_global();
        }
    }

    pub fn release(&mut self) {
        for t in self.threads.values() {
            unhook(t.hook);
        }
        self.threads.clear();
        self.windows.clear();
        self.moving = None;
        unhook(self.global);
        self.global = null_mut();
    }

    fn go_global(&mut self) {
        if self.global.is_null() {
            self.release();
            self.global = self.install(0);
        }
    }

    fn install(&self, tid: u32) -> HWINEVENTHOOK {
        unsafe {
            SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
                null_mut(),
                Some(self.callback),
                0,
                tid,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        }
    }

    /// Drop windows whose destroy event never reached us.
    fn prune(&mut self) {
        let dead: Vec<isize> = self
            .windows
            .keys()
            .copied()
            .filter(|&h| unsafe { IsWindow(h as HWND) == 0 })
            .collect();
        for h in dead {
            self.forget(h as HWND);
        }
        self.prune_at = (self.windows.len() * 2).max(256);
    }
}

fn unhook(hook: HWINEVENTHOOK) {
    if !hook.is_null() {
        unsafe {
            UnhookWinEvent(hook);
        }
    }
}

unsafe extern "system" fn track_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    (*(lparam as *mut LocationHooks)).track(hwnd);
    TRUE
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_windows::{enter_private_desktop, window};
    use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_MAXIMIZE, SW_RESTORE};

    unsafe extern "system" fn ignore(
        _: HWINEVENTHOOK,
        _: u32,
        _: HWND,
        _: i32,
        _: i32,
        _: u32,
        _: u32,
    ) {
    }

    #[test]
    fn follows_threads_with_real_windows_and_lets_go_after_the_last_one() {
        enter_private_desktop("hooks");
        let (a, b, tool) = (window(0), window(0), window(WS_EX_TOOLWINDOW));
        let mut hooks = LocationHooks::new(ignore);
        hooks.configure(false);
        hooks.track(tool);
        hooks.track(a);
        assert_eq!((hooks.threads.len(), hooks.windows.len()), (1, 2));
        hooks.forget(a);
        assert_eq!(hooks.threads.len(), 1);
        hooks.forget(b);
        assert!(hooks.threads.is_empty());
        hooks.configure(true);
        assert!(!hooks.global.is_null());
        hooks.release();
        assert!(hooks.global.is_null());
    }

    #[test]
    fn only_a_restored_window_is_muted_and_only_until_the_drag_ends() {
        enter_private_desktop("drag");
        let hwnd = window(0);
        let mut hooks = LocationHooks::new(ignore);
        hooks.configure(false);
        let audible = |h: &LocationHooks| h.threads.values().all(|t| !t.hook.is_null());

        unsafe { ShowWindow(hwnd, SW_MAXIMIZE) };
        hooks.begin_move(hwnd);
        hooks.mute_if_irrelevant(hwnd, true);
        assert!(audible(&hooks), "leaving maximized must be heard");
        unsafe { ShowWindow(hwnd, SW_RESTORE) };
        hooks.mute_if_irrelevant(hwnd, false);
        assert!(audible(&hooks), "rules and fullscreen need positions");
        hooks.mute_if_irrelevant(hwnd, true);
        assert!(!audible(&hooks));
        hooks.end_move();
        assert!(audible(&hooks));

        hooks.begin_move(hwnd);
        hooks.mute_if_irrelevant(hwnd, true);
        hooks.forget(hwnd);
        assert!(hooks.threads.is_empty(), "destroyed mid-drag");
        hooks.release();
    }
}
