//! Where the time between "window is maximized" and "taskbar restyled" goes, without GlassBar.
use crate::desk::*;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::UI::Accessibility::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
static EV: Mutex<Vec<(u32, i32, bool, Instant)>> = Mutex::new(vec![]);
static WIN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
unsafe extern "system" fn on(_: HWINEVENTHOOK, e: u32, h: HWND, o: i32, _: i32, _: u32, _: u32) {
    EV.lock().unwrap().push((
        e,
        o,
        h as usize == WIN.load(std::sync::atomic::Ordering::Relaxed),
        Instant::now(),
    ));
}
pub fn run(own_thread: bool) {
    let d = Desk::enter();
    let host = d.spawn_host(1, 12, 198);
    let win = host.wins[6];
    WIN.store(win as usize, std::sync::atomic::Ordering::Relaxed);
    let name = d.name.clone();
    std::thread::spawn(move || unsafe {
        use windows_sys::Win32::System::StationsAndDesktops::*;
        SetThreadDesktop(OpenDesktopW(w(&name).as_ptr(), 0, 0, 0x1000_0000));
        SetWinEventHook(1, 0x7fffffff, std::ptr::null_mut(), Some(on), 0, 0, 0);
        let c = w("Static");
        let sh = CreateWindowExW(
            0,
            c.as_ptr(),
            c.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        let msg = RegisterWindowMessageW(w("SHELLHOOK").as_ptr());
        println!("shell hook registered: {}", RegisterShellHookWindow(sh));
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) > 0 {
            if m.message == msg {
                EV.lock().unwrap().push((
                    0xF000 + m.wParam as u32,
                    0,
                    m.lParam as usize == WIN.load(std::sync::atomic::Ordering::Relaxed),
                    Instant::now(),
                ));
            }
        }
    });
    std::thread::sleep(Duration::from_millis(300));
    for i in 0..6 {
        EV.lock().unwrap().clear();
        let max = i % 2 == 0;
        let t0 = Instant::now();
        unsafe {
            if own_thread {
                PostMessageW(
                    win,
                    WM_SYSCOMMAND,
                    if max { SC_MAXIMIZE } else { SC_RESTORE } as usize,
                    0,
                );
            } else {
                ShowWindowAsync(win, if max { SW_MAXIMIZE } else { SW_RESTORE });
            }
            while (IsZoomed(win) != 0) != max {
                std::hint::spin_loop();
            }
        }
        let z = Instant::now();
        std::thread::sleep(Duration::from_millis(300));
        print!(
            "{} flag@{:.2}ms after request; then ",
            if max { "max" } else { "res" },
            (z - t0).as_secs_f64() * 1e3
        );
        for (e, o, me, t) in EV.lock().unwrap().iter() {
            print!(
                " {:X}{}{}@{:.2}",
                e,
                if *o != 0 {
                    format!("/{o}")
                } else {
                    String::new()
                },
                if *me { "" } else { "(other)" },
                if *t > z {
                    (*t - z).as_secs_f64()
                } else {
                    -((z - *t).as_secs_f64())
                } * 1e3
            );
        }
        println!();
    }
}
