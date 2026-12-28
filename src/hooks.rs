//! Where GlassBar listens for window moves and resizes.
//!
//! Windows reports every mouse move, caret blink and child-control shift through the same
//! event as a maximize. A desktop-wide hook wakes GlassBar for all of them. Listening only to
//! threads that own real top-level windows avoids most of that, and a drag that cannot change
//! the taskbar is not listened to until it ends.
use std::collections::{HashMap, HashSet};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, TRUE};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowLongW, GetWindowThreadProcessId, IsWindow,
    IsWindowVisible, IsZoomed, EVENT_OBJECT_LOCATIONCHANGE, GWL_EXSTYLE, GWL_STYLE,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WS_CHILD, WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX,
};

pub type WinEventProc =
    unsafe extern "system" fn(HWINEVENTHOOK, u32, HWND, i32, i32, u32, u32) -> ();

struct ThreadHook {
    /// Null while the desktop-wide hook covers for it, or while the thread is muted.
    hook: HWINEVENTHOOK,
    windows: u32,
}

pub struct LocationHooks {
    callback: WinEventProc,
    /// Always listen to the whole desktop.
    desktop_wide: bool,
    /// Installed when `desktop_wide` is set or some window's thread is still unknown.
    global: HWINEVENTHOOK,
    threads: HashMap<u32, ThreadHook>,
    windows: HashMap<isize, u32>,
    /// Consoles that have not sent an event yet. Windows names the wrong thread for them:
    /// `GetWindowThreadProcessId` returns the shell's thread, not the console host's.
    unknown: HashSet<isize>,
    prune_at: usize,
    /// Window inside a move/size loop.
    moving: HWND,
    muted: Option<u32>,
}

impl LocationHooks {
    pub fn new(callback: WinEventProc) -> Self {
        Self {
            callback,
            desktop_wide: false,
            global: null_mut(),
            threads: HashMap::new(),
            windows: HashMap::new(),
            unknown: HashSet::new(),
            prune_at: 256,
            moving: null_mut(),
            muted: None,
        }
    }

    /// Start or switch listening. `desktop_wide` is for setups with no keepalive safety net.
    pub fn configure(&mut self, desktop_wide: bool) {
        self.desktop_wide = desktop_wide;
        self.resync();
        self.place();
    }

    /// Pick up windows that became relevant without an event, and drop dead ones.
    pub fn resync(&mut self) {
        let dead: Vec<isize> = self
            .unknown
            .iter()
            .copied()
            .filter(|&h| is_dead(h))
            .collect();
        for h in dead {
            self.forget(h as HWND);
        }
        unsafe {
            EnumWindows(Some(track_cb), self as *mut Self as LPARAM);
        }
    }

    /// Listen to the thread behind `hwnd` if it is a normal top-level window.
    /// `event_thread` is the thread named by an event about this very window.
    pub fn track(&mut self, hwnd: HWND, event_thread: Option<u32>) {
        let key = hwnd as isize;
        let known = self.windows.get(&key).copied();
        if event_thread.is_none() && (known.is_some() || self.unknown.contains(&key)) {
            return;
        }
        unsafe {
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            // Tooltips and overlays never count. A tool window with a maximize button may yet
            // turn into an ordinary window, which raises no event of its own.
            let is_overlay = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
                && style & WS_MAXIMIZEBOX == 0;
            if IsWindowVisible(hwnd) == 0 || style & WS_CHILD != 0 || is_overlay {
                return;
            }
        }
        let tid = if is_console(hwnd) {
            event_thread
        } else {
            Some(unsafe { GetWindowThreadProcessId(hwnd, null_mut()) }).filter(|&t| t != 0)
        };
        if tid.is_some() && tid == known {
            return;
        }
        // Otherwise Windows recycled the handle for a window on another thread.
        self.forget(hwnd);
        match tid {
            Some(tid) => {
                if self.windows.len() >= self.prune_at {
                    self.prune();
                }
                self.windows.insert(key, tid);
                self.threads
                    .entry(tid)
                    .or_insert(ThreadHook {
                        hook: null_mut(),
                        windows: 0,
                    })
                    .windows += 1;
            }
            None => {
                self.unknown.insert(key);
            }
        }
        self.place();
    }

    /// Whether the next event about `hwnd` would tell us its thread.
    pub fn is_unknown(&self, hwnd: HWND) -> bool {
        self.unknown.contains(&(hwnd as isize))
    }

    /// Stop following a destroyed window, and its thread once no windows are left on it.
    pub fn forget(&mut self, hwnd: HWND) {
        if !self.moving.is_null() && self.moving == hwnd {
            self.end_move();
        }
        if self.unknown.remove(&(hwnd as isize)) {
            self.place();
        }
        let Some(tid) = self.windows.remove(&(hwnd as isize)) else {
            return;
        };
        if let Some(t) = self.threads.get_mut(&tid) {
            t.windows -= 1;
            if t.windows == 0 {
                unhook(&mut t.hook);
                self.threads.remove(&tid);
            }
        }
    }

    pub fn begin_move(&mut self, hwnd: HWND) {
        self.end_move();
        self.moving = hwnd;
    }

    /// While a restored window is being dragged its position cannot matter, so mute it.
    /// Dragging a maximized window stays audible until the drag has restored it.
    pub fn mute_if_irrelevant(&mut self, hwnd: HWND, only_maximized_matters: bool) {
        if !only_maximized_matters
            || self.moving != hwnd
            || self.muted.is_some()
            || !self.global.is_null()
            || unsafe { IsZoomed(hwnd) != 0 }
        {
            return;
        }
        let Some(&tid) = self.windows.get(&(hwnd as isize)) else {
            return;
        };
        if let Some(t) = self.threads.get_mut(&tid) {
            unhook(&mut t.hook);
            self.muted = Some(tid);
        }
    }

    /// Windows whose changes go unheard right now.
    pub fn muted_windows(&self) -> impl Iterator<Item = HWND> + '_ {
        let muted = self.muted;
        self.windows
            .iter()
            .filter(move |(_, &tid)| Some(tid) == muted)
            .map(|(&h, _)| h as HWND)
    }

    /// Listen again. The caller must evaluate afterwards to catch what happened meanwhile.
    pub fn end_move(&mut self) {
        self.moving = null_mut();
        if self.muted.take().is_some() {
            self.place();
        }
    }

    pub fn release(&mut self) {
        for t in self.threads.values_mut() {
            unhook(&mut t.hook);
        }
        unhook(&mut self.global);
        self.threads.clear();
        self.windows.clear();
        self.unknown.clear();
        self.moving = null_mut();
        self.muted = None;
    }

    /// Install what the current bookkeeping calls for. New hooks go in before old ones come
    /// out, so there is no moment without cover.
    fn place(&mut self) {
        if !self.desktop_wide && self.unknown.is_empty() {
            let missing: Vec<u32> = self
                .threads
                .iter()
                .filter(|(&tid, t)| t.hook.is_null() && Some(tid) != self.muted)
                .map(|(&tid, _)| tid)
                .collect();
            for tid in missing {
                let hook = self.install(tid);
                if let Some(t) = self.threads.get_mut(&tid) {
                    t.hook = hook;
                }
                // Never go deaf: a live window we cannot follow by thread needs the wide hook.
                if hook.is_null() && self.windows.iter().any(|(&h, &t)| t == tid && !is_dead(h)) {
                    self.desktop_wide = true;
                }
            }
        }
        if self.desktop_wide || !self.unknown.is_empty() {
            if self.global.is_null() {
                self.global = self.install(0);
            }
            if !self.global.is_null() {
                for t in self.threads.values_mut() {
                    unhook(&mut t.hook);
                }
                self.muted = None;
            }
        } else {
            unhook(&mut self.global);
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
            .filter(|&h| is_dead(h))
            .collect();
        for h in dead {
            self.forget(h as HWND);
        }
        self.prune_at = (self.windows.len() * 2).max(256);
    }
}

fn is_dead(hwnd: isize) -> bool {
    unsafe { IsWindow(hwnd as HWND) == 0 }
}

fn is_console(hwnd: HWND) -> bool {
    let mut buf = [0u16; 32];
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) }.max(0) as usize;
    crate::accent::utf16_eq_ascii(&buf[..len], "ConsoleWindowClass")
}

fn unhook(hook: &mut HWINEVENTHOOK) {
    if !hook.is_null() {
        unsafe {
            UnhookWinEvent(*hook);
        }
        *hook = null_mut();
    }
}

unsafe extern "system" fn track_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    (*(lparam as *mut LocationHooks)).track(hwnd, None);
    TRUE
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_windows::{enter_private_desktop, window};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowLongW, ShowWindow, SW_MAXIMIZE, SW_RESTORE,
    };

    fn overlay() -> HWND {
        let hwnd = window(WS_EX_TOOLWINDOW);
        unsafe {
            let style = GetWindowLongW(hwnd, GWL_STYLE) & !(WS_MAXIMIZEBOX as i32);
            SetWindowLongW(hwnd, GWL_STYLE, style);
        }
        hwnd
    }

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
        let (a, b, tool) = (window(0), window(0), overlay());
        let mut hooks = LocationHooks::new(ignore);
        hooks.configure(false);
        hooks.track(tool, None);
        hooks.track(a, None);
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
