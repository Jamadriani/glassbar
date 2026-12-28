//! Read-only look at the real desktop: how many windows, what events arrive, what calls cost.
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ptr::null_mut;
use std::time::Instant;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Accessibility::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

thread_local!(static EV: RefCell<BTreeMap<(u32, &'static str), u32>> = const { RefCell::new(BTreeMap::new()) });

unsafe extern "system" fn on(
    _: HWINEVENTHOOK,
    ev: u32,
    h: HWND,
    obj: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    let kind = if obj == OBJID_CURSOR {
        "cursor"
    } else if obj == OBJID_CARET {
        "caret"
    } else if h.is_null() || obj != OBJID_WINDOW || child != 0 {
        "other-object"
    } else if GetWindowLongW(h, GWL_STYLE) as u32 & WS_CHILD != 0 {
        "child-window"
    } else {
        "TOP-LEVEL"
    };
    EV.with(|m| *m.borrow_mut().entry((ev, kind)).or_default() += 1);
}

unsafe extern "system" fn collect(h: HWND, l: LPARAM) -> BOOL {
    (*(l as *mut Vec<HWND>)).push(h);
    1
}

fn time(label: &str, n: u32, mut f: impl FnMut()) {
    let mut best = f64::MAX;
    for _ in 0..5 {
        let t = Instant::now();
        for _ in 0..n {
            f()
        }
        best = best.min(t.elapsed().as_nanos() as f64 / n as f64);
    }
    println!("{label:<40} {best:>10.0} ns");
}

pub fn run(secs: u64) {
    unsafe {
        let mut all: Vec<HWND> = vec![];
        EnumWindows(Some(collect), &mut all as *mut _ as isize);
        let vis: Vec<HWND> = all
            .iter()
            .copied()
            .filter(|&h| IsWindowVisible(h) != 0 && IsIconic(h) == 0)
            .collect();
        println!(
            "top-level windows {}  visible {}  maximized {}",
            all.len(),
            vis.len(),
            vis.iter().filter(|&&h| IsZoomed(h) != 0).count()
        );
        let h = vis[0];
        time("EnumWindows (empty callback+push)", 200, || {
            let mut v: Vec<HWND> = Vec::with_capacity(1024);
            EnumWindows(Some(collect), &mut v as *mut _ as isize);
        });
        time("IsWindowVisible", 10000, || {
            IsWindowVisible(h);
        });
        time("IsZoomed", 10000, || {
            IsZoomed(h);
        });
        time("GetWindowLongW", 10000, || {
            GetWindowLongW(h, GWL_STYLE);
        });
        time("GetWindowRect", 10000, || {
            let mut r = std::mem::zeroed();
            GetWindowRect(h, &mut r);
        });
        time("MonitorFromWindow", 10000, || {
            MonitorFromWindow(h, 2);
        });
        time("GetClassNameW", 10000, || {
            let mut b = [0u16; 128];
            GetClassNameW(h, b.as_mut_ptr(), 128);
        });
        time("GetWindowThreadProcessId", 10000, || {
            let mut p = 0;
            GetWindowThreadProcessId(h, &mut p);
        });
        time("GetForegroundWindow", 10000, || {
            GetForegroundWindow();
        });
        time("DWMWA_CLOAKED", 2000, || {
            let mut c = 0u32;
            DwmGetWindowAttribute(h, DWMWA_CLOAKED as u32, &mut c as *mut _ as *mut _, 4);
        });
        time("SetTimer+KillTimer", 2000, || {
            SetTimer(null_mut(), 0, 80, None);
        });
        let mut msg: MSG = std::mem::zeroed();
        let hook = SetWinEventHook(1, 0x7fffffff, null_mut(), Some(on), 0, 0, 0);
        SetTimer(null_mut(), 0, 100, None);
        let t = Instant::now();
        while t.elapsed().as_secs() < secs && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
        UnhookWinEvent(hook);
        println!("events over {secs}s:");
        EV.with(|m| {
            for ((e, k), n) in m.borrow().iter() {
                println!("  0x{e:04X} {k:<14} {n}");
            }
        });
    }
}
