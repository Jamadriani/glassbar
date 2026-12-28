use crate::{desk::*, trace};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Accessibility::NotifyWinEvent;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}
struct Rig {
    log: trace::Log,
    app: HWND,
    copy: std::path::PathBuf,
    cfg: std::path::PathBuf,
    t: std::thread::JoinHandle<()>,
    pid: u32,
}
impl Rig {
    fn new(d: &Desk, exe: &str, text: &str) -> Self {
        let (copy, cfg) = private_copy(exe, text);
        let log: trace::Log = Arc::new(Mutex::new(vec![]));
        let (cmd, l2, dn) = (
            format!("\"{}\" --config \"{}\"", copy.display(), cfg.display()),
            log.clone(),
            d.name.clone(),
        );
        let t = std::thread::spawn(move || {
            let pi = Desk { name: dn }.spawn(&cmd, DEBUG_ONLY_THIS_PROCESS);
            trace::pump(pi, l2);
        });
        let app = wait_for("GlassBar", || find("GlassBar_ControlWindow_Class"));
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(app, &mut pid);
        }
        sleep(700);
        Rig {
            log,
            app,
            copy,
            cfg,
            t,
            pid,
        }
    }
    fn n(&self) -> usize {
        self.log.lock().unwrap().len()
    }
    fn last(&self) -> String {
        self.log.lock().unwrap().last().map_or("none".into(), |c| {
            format!("{}/{:08X}", c.policy[0], c.policy[2])
        })
    }
    /// Run `f`, optionally with unrelated window noise, and say when the style changed.
    fn act(&self, what: &str, ms: u64, noise: Option<HWND>, f: impl FnOnce()) {
        let before = self.log.lock().unwrap().last().map(|c| c.policy);
        let from = self.n();
        let t0 = Instant::now();
        f();
        let mut i = 0;
        while t0.elapsed().as_millis() < ms as u128 {
            if let Some(h) = noise {
                i += 1;
                unsafe {
                    ShowWindow(h, if i % 2 == 0 { SW_HIDE } else { SW_SHOWNA });
                }
            }
            sleep(100);
        }
        let l = self.log.lock().unwrap();
        let ch = l[from.min(l.len())..]
            .iter()
            .find(|c| Some(c.policy) != before);
        drop_print(
            what,
            ch.map(|c| (c.at.saturating_duration_since(t0)).as_secs_f64() * 1e3),
            l.last().map(|c| c.policy),
            l.len() - from,
        );
    }
    fn quit(self) {
        unsafe {
            PostMessageW(self.app, WM_APP + 41, 0, 0);
        }
        self.t.join().unwrap();
        cleanup(&self.copy);
    }
}
fn drop_print(what: &str, at: Option<f64>, p: Option<[u32; 4]>, calls: usize) {
    println!(
        "  {what:<52} {:<16} now={} calls={calls}",
        at.map_or("NO CHANGE".into(), |m| format!("changed {m:.0}ms")),
        p.map_or("none".into(), |p| format!("{}/{:08X}", p[0], p[2]))
    );
}
fn mk(ex: u32, st: u32, parent: HWND) -> HWND {
    let c = w("Static");
    unsafe {
        let h = CreateWindowExW(
            ex,
            c.as_ptr(),
            c.as_ptr(),
            st,
            20,
            20,
            400,
            300,
            parent,
            null_mut(),
            null_mut(),
            null(),
        );
        assert!(!h.is_null());
        h
    }
}
fn cfgt(keep: &str, extra: &str) -> String {
    format!("[general]\nkeepalive_ms = {keep}\nshow_tray_icon = false\n[transitions]\nenabled = false\n{extra}")
}

pub fn run(exe: &str, which: &[String]) {
    let d = Desk::enter();
    println!("== {exe}");
    for s in which {
        println!("[{s}]");
        one(&d, exe, s);
        wait_for("host exit", || find("BenchReady").is_none().then_some(()));
    }
}
fn one(d: &Desk, exe: &str, s: &str) {
    let host = d.spawn_host(1, 3, 10);
    let noise = mk(WS_EX_TOOLWINDOW, WS_POPUP, null_mut());
    unsafe {
        match s {
            "console" => {
                let r = Rig::new(d, exe, &cfgt("250", ""));
                let pi = d.spawn("cmd.exe /k title probe", CREATE_NEW_CONSOLE);
                let h = wait_for("console", || find("ConsoleWindowClass"));
                sleep(800);
                let mut pid = 0;
                let tid = GetWindowThreadProcessId(h, &mut pid);
                println!("  cmd pid={} tid={}  GetWindowThreadProcessId -> pid={pid} tid={tid} visible={}", pi.dwProcessId, pi.dwThreadId, IsWindowVisible(h));
                for _ in 0..2 {
                    r.act("maximize open console", 3000, None, || {
                        ShowWindowAsync(h, SW_MAXIMIZE);
                    });
                    println!("  zoomed={}", IsZoomed(h));
                    r.act(
                        "  then unrelated tooltip activity",
                        2000,
                        Some(noise),
                        || (),
                    );
                    r.act("restore console", 3000, None, || {
                        ShowWindowAsync(h, SW_RESTORE);
                    });
                    println!("  zoomed={}", IsZoomed(h));
                    r.act(
                        "  then unrelated tooltip activity",
                        2000,
                        Some(noise),
                        || (),
                    );
                }
                TerminateProcess(pi.hProcess, 0);
                r.quit();
            }
            "toolstyle" => {
                let h = mk(
                    WS_EX_TOOLWINDOW,
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    null_mut(),
                );
                let r = Rig::new(d, exe, &cfgt("250", ""));
                SetWindowLongW(
                    h,
                    GWL_EXSTYLE,
                    GetWindowLongW(h, GWL_EXSTYLE) & !(WS_EX_TOOLWINDOW as i32),
                );
                SetWindowPos(
                    h,
                    null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE,
                );
                sleep(300);
                r.act("maximize ex-tool window", 2000, None, || {
                    ShowWindow(h, SW_MAXIMIZE);
                });
                r.act("  then tooltip activity", 2000, Some(noise), || ());
                DestroyWindow(h);
                r.quit();
            }
            "reparent" => {
                let p = mk(0, WS_OVERLAPPEDWINDOW, null_mut());
                let h = mk(0, WS_CHILD | WS_VISIBLE, p);
                let r = Rig::new(d, exe, &cfgt("250", ""));
                SetParent(h, null_mut());
                SetWindowLongW(h, GWL_STYLE, (WS_OVERLAPPEDWINDOW | WS_VISIBLE) as i32);
                SetWindowPos(
                    h,
                    null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE,
                );
                sleep(300);
                println!("  visible={}", IsWindowVisible(h));
                r.act("maximize undocked child", 2000, None, || {
                    ShowWindow(h, SW_MAXIMIZE);
                });
                r.act("  then tooltip activity", 2000, Some(noise), || ());
                DestroyWindow(h);
                DestroyWindow(p);
                r.quit();
            }
            "redraw" => {
                let h = mk(0, WS_OVERLAPPEDWINDOW, null_mut());
                let r = Rig::new(d, exe, &cfgt("250", ""));
                SetWindowLongW(h, GWL_STYLE, (WS_OVERLAPPEDWINDOW | WS_VISIBLE) as i32);
                sleep(200);
                r.act("maximize window shown by style bit", 2000, None, || {
                    ShowWindow(h, SW_MAXIMIZE);
                });
                r.act("  then tooltip activity", 2000, Some(noise), || ());
                DestroyWindow(h);
                r.quit();
            }
            "alpha" => {
                let h = mk(WS_EX_LAYERED, WS_OVERLAPPEDWINDOW, null_mut());
                SetLayeredWindowAttributes(h, 0, 0, LWA_ALPHA);
                let r = Rig::new(d, exe, &cfgt("250", ""));
                r.act("show maximized at alpha 0", 500, None, || {
                    ShowWindow(h, SW_SHOWMAXIMIZED);
                });
                r.act("fade in to alpha 255", 1000, None, || {
                    SetLayeredWindowAttributes(h, 0, 255, LWA_ALPHA);
                });
                r.act("  then tooltip activity", 3000, Some(noise), || ());
                r.act(
                    "fade out to alpha 0 + tooltip activity",
                    3000,
                    Some(noise),
                    || {
                        SetLayeredWindowAttributes(h, 0, 0, LWA_ALPHA);
                    },
                );
                DestroyWindow(h);
                r.quit();
            }
            "kill" => {
                let r = Rig::new(d, exe, &cfgt("250", ""));
                ShowWindow(host.wins[1], SW_MINIMIZE);
                // second window-owning process: a console-free copy of ourselves
                let me = std::env::current_exe().unwrap();
                let pi = d.spawn(&format!("\"{}\" one", me.display()), CREATE_NO_WINDOW);
                let h = wait_for("one", || find("BenchOne"));
                sleep(400);
                r.act("maximize", 800, None, || {
                    ShowWindowAsync(h, SW_MAXIMIZE);
                });
                r.act("TerminateProcess its owner", 1500, None, || {
                    TerminateProcess(pi.hProcess, 0);
                });
                r.act("  then tooltip activity", 1500, Some(noise), || ());
                r.quit();
            }
            "explorer" => {
                let r = Rig::new(d, exe, &cfgt("250", ""));
                let bar = find("Shell_TrayWnd").unwrap();
                PostMessageW(bar, WM_CLOSE, 0, 0); // DefWindowProc destroys it on its own thread
                sleep(1200);
                println!("  gone={}", IsWindow(bar) == 0);
                let mut c: WNDCLASSW = std::mem::zeroed();
                let n = w("Shell_TrayWnd");
                c.lpfnWndProc = Some(dp);
                c.lpszClassName = n.as_ptr();
                RegisterClassW(&c);
                let from = r.n();
                let mut nb = null_mut();
                r.act("new taskbar, no TaskbarCreated message", 1500, None, || {
                    nb = CreateWindowExW(
                        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                        n.as_ptr(),
                        n.as_ptr(),
                        WS_POPUP,
                        0,
                        1040,
                        1920,
                        40,
                        null_mut(),
                        null_mut(),
                        null_mut(),
                        null(),
                    );
                    ShowWindow(nb, SW_SHOWNA);
                });
                r.act("  then tooltip activity", 2000, Some(noise), || ());
                println!(
                    "  calls on new taskbar: {}",
                    r.log.lock().unwrap()[from..]
                        .iter()
                        .filter(|c| c.hwnd == nb as usize)
                        .count()
                );
                DestroyWindow(nb);
                r.quit();
            }
            "keep60" => {
                let r = Rig::new(d, exe, &cfgt("60000", ""));
                sleep(500);
                r.act(
                    "tooltip activity, keepalive 60 s (calls = repairs)",
                    3000,
                    Some(noise),
                    || (),
                );
                r.act("other window moves", 1000, None, || {
                    for i in 0..5 {
                        SetWindowPos(
                            host.wins[0],
                            null_mut(),
                            i * 9,
                            9,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                        sleep(100);
                    }
                });
                r.quit();
            }
            "dragpeer" => {
                let r = Rig::new(d, exe, &cfgt("250", ""));
                let a = host.wins[0];
                NotifyWinEvent(EVENT_SYSTEM_MOVESIZESTART, a, OBJID_WINDOW, 0);
                sleep(100);
                r.act(
                    "peer window on same thread maximizes mid-drag",
                    1500,
                    None,
                    || {
                        ShowWindow(host.wins[1], SW_MAXIMIZE);
                    },
                );
                r.act("drag ends", 500, None, || {
                    NotifyWinEvent(EVENT_SYSTEM_MOVESIZEEND, a, OBJID_WINDOW, 0)
                });
                r.quit();
            }
            "slowtray" => {
                let r = {
                    let t = cfgt("250", "").replace("icon = false", "icon = true");
                    let h = host.wins[1];
                    let j = {
                        let h = h as usize;
                        let dn = d.name.clone();
                        std::thread::spawn(move || {
                            let _ = dn;
                            wait_for("gb", || find("GlassBar_ControlWindow_Class"));
                            sleep(400);
                            ShowWindowAsync(h as HWND, SW_MAXIMIZE);
                        })
                    };
                    let _ = j;
                    Rig::new(d, exe, &t)
                };
                println!("  maximized during tray wait; style now {}", r.last());
                sleep(4000);
                println!("  4 s later {} zoomed={}", r.last(), IsZoomed(host.wins[1]));
                r.quit();
            }
            "cloak" => {
                let own = mk(0, WS_OVERLAPPEDWINDOW | WS_VISIBLE, null_mut());
                let h = mk(0, WS_OVERLAPPEDWINDOW | WS_VISIBLE, own);
                let r = Rig::new(d, exe, &cfgt("250", ""));
                let set = |x: HWND, v: u32| {
                    DwmSetWindowAttribute(x, DWMWA_CLOAK as u32, &v as *const u32 as _, 4)
                };
                let get = |x: HWND| {
                    let mut v = 9u32;
                    DwmGetWindowAttribute(x, DWMWA_CLOAKED as u32, &mut v as *mut u32 as _, 4);
                    v
                };
                r.act("maximize owned", 500, None, || {
                    ShowWindow(h, SW_MAXIMIZE);
                });
                r.act("cloak owned itself", 800, None, || {
                    println!("  hr={:X}", set(h, 1));
                });
                println!("  cloaked={}", get(h));
                r.act("uncloak owned itself", 800, None, || {
                    set(h, 0);
                });
                r.act("cloak owner", 800, None, || {
                    set(own, 1);
                });
                println!("  owner={} owned={}", get(own), get(h));
                r.act("  then tooltip activity", 1500, Some(noise), || ());
                r.act("uncloak owner", 800, None, || {
                    set(own, 0);
                });
                r.act("  then tooltip activity", 1500, Some(noise), || ());
                DestroyWindow(own);
                r.quit();
            }
            "title" => {
                let h = mk(0, WS_OVERLAPPEDWINDOW | WS_VISIBLE, null_mut());
                let r = Rig::new(d, exe, &cfgt("250", "[[rules]]\ntitle_contains = \"zebra\"\nwhen = \"visible\"\nmode = \"opaque\"\ncolor = \"#445566\"\n"));
                let pump = |ms: u64| {
                    let t = Instant::now();
                    let mut m: MSG = std::mem::zeroed();
                    while t.elapsed().as_millis() < ms as u128 {
                        while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                            DispatchMessageW(&m);
                        }
                        sleep(1);
                    }
                };
                SetWindowTextW(h, w("zebra").as_ptr());
                pump(500);
                println!("  after title change {}", r.last());
                ShowWindow(noise, SW_SHOWNA);
                pump(500);
                println!("  after tooltip shows {}", r.last());
                SetWindowTextW(h, w("x").as_ptr());
                pump(300);
                SetWindowPos(
                    noise,
                    null_mut(),
                    77,
                    9,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
                pump(500);
                println!("  title back, tooltip moves {}", r.last());
                DestroyWindow(h);
                r.quit();
            }
            "orphan" => {
                let r = Rig::new(d, exe, &cfgt("250", ""));
                let pi = d.spawn(
                    "cmd.exe /c \"start /b ping -n 25 127.0.0.1 & ping -n 4 127.0.0.1\"",
                    CREATE_NEW_CONSOLE,
                );
                let h = wait_for("console", || find("ConsoleWindowClass"));
                sleep(900);
                let mut pid = 0;
                let t1 = GetWindowThreadProcessId(h, &mut pid);
                let p1 = pid;
                r.act("maximize, first owner alive", 700, None, || {
                    ShowWindowAsync(h, SW_MAXIMIZE);
                });
                r.act("restore", 700, None, || {
                    ShowWindowAsync(h, SW_RESTORE);
                });
                WaitForSingleObject(pi.hProcess, 10000);
                sleep(500);
                let t2 = GetWindowThreadProcessId(h, &mut pid);
                println!(
                    "  owner was pid={p1} tid={t1}, now pid={pid} tid={t2}, fg={} alive={}",
                    GetForegroundWindow() == h,
                    IsWindow(h)
                );
                r.act("maximize, first owner gone", 2000, None, || {
                    ShowWindowAsync(h, SW_MAXIMIZE);
                });
                println!("  zoomed={}", IsZoomed(h));
                r.act("  then tooltip activity", 1000, Some(noise), || ());
                r.act("restore", 1500, None, || {
                    ShowWindowAsync(h, SW_RESTORE);
                });
                while IsWindow(h) != 0 {
                    sleep(200);
                }
                r.quit();
            }
            "setredraw" => {
                let h = host.wins[0];
                let r = Rig::new(d, exe, &cfgt("250", ""));
                r.act("maximize", 500, None, || {
                    ShowWindow(h, SW_MAXIMIZE);
                });
                r.act(
                    "WM_SETREDRAW off + other window minimizes",
                    500,
                    None,
                    || {
                        SendMessageW(h, WM_SETREDRAW, 0, 0);
                        ShowWindow(host.wins[1], SW_MINIMIZE);
                    },
                );
                println!("  visible={}", IsWindowVisible(h));
                r.act("WM_SETREDRAW on", 700, None, || {
                    SendMessageW(h, WM_SETREDRAW, 1, 0);
                });
                println!("  visible={}", IsWindowVisible(h));
                r.act("  then tooltip activity", 1500, Some(noise), || ());
                r.quit();
            }
            "maxtool" => {
                let h = mk(
                    WS_EX_TOOLWINDOW,
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_MAXIMIZE,
                    null_mut(),
                );
                ShowWindow(h, SW_MAXIMIZE);
                let r = Rig::new(d, exe, &cfgt("250", ""));
                r.act(
                    "maximized tool window becomes app window",
                    1000,
                    None,
                    || {
                        SetWindowLongW(
                            h,
                            GWL_EXSTYLE,
                            GetWindowLongW(h, GWL_EXSTYLE) & !(WS_EX_TOOLWINDOW as i32),
                        );
                        SetWindowPos(
                            h,
                            null_mut(),
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE
                                | SWP_NOSIZE
                                | SWP_NOZORDER
                                | SWP_FRAMECHANGED
                                | SWP_NOACTIVATE,
                        );
                    },
                );
                r.act("  then tooltip activity", 2000, Some(noise), || ());
                DestroyWindow(h);
                r.quit();
            }
            "toolpeer" => {
                let h = mk(
                    WS_EX_TOOLWINDOW,
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    null_mut(),
                );
                let r = Rig::new(d, exe, &cfgt("250", ""));
                SetWindowLongW(h, GWL_EXSTYLE, 0);
                println!("  foreground={}", GetForegroundWindow() == h);
                for _ in 0..3 {
                    r.act("maximize", 1500, None, || {
                        ShowWindow(h, SW_MAXIMIZE);
                    });
                    r.act("restore", 500, None, || {
                        ShowWindow(h, SW_RESTORE);
                    });
                }
                DestroyWindow(h);
                r.quit();
            }
            "concost" => {
                let r = Rig::new(d, exe, &cfgt("250", ""));
                let p = OpenProcess(PROCESS_QUERY_INFORMATION, 0, r.pid);
                ShowWindow(noise, SW_SHOWNA);
                sleep(400);
                let cost = |l: &str| {
                    sleep(500);
                    let a = cycles(p);
                    sleep(1500);
                    let idle = cycles(p) - a;
                    let a = cycles(p);
                    for i in 0..750 {
                        SetWindowPos(
                            noise,
                            null_mut(),
                            i % 200,
                            9,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                        sleep(1);
                    }
                    let b = cycles(p) - a;
                    println!(
                        "  {l}: idle1.5s={}M, 750 tool moves={}M",
                        idle / 1_000_000,
                        b / 1_000_000
                    );
                };
                cost("before console");
                let pi = d.spawn("cmd.exe /k title probe", CREATE_NEW_CONSOLE);
                wait_for("console", || find("ConsoleWindowClass"));
                cost("console open");
                TerminateProcess(pi.hProcess, 0);
                sleep(500);
                cost("console closed");
                CloseHandle(p);
                r.quit();
            }
            "trans" => {
                let h = host.wins[0];
                for fps in [15, 60, 144] {
                    for dur in [10, 75, 600] {
                        let r = Rig::new(d, exe, &format!("[general]\nkeepalive_ms = 250\nshow_tray_icon = false\n[transitions]\nenabled = true\nfps = {fps}\nduration_ms = {dur}\n"));
                        let mut x = 12345u64;
                        let mut bad = 0;
                        for i in 0..12 {
                            for _ in 0..(3 + i % 4) {
                                x = x
                                    .wrapping_mul(6364136223846793005)
                                    .wrapping_add(1442695040888963407);
                                ShowWindow(
                                    h,
                                    if x >> 40 & 1 == 0 {
                                        SW_MAXIMIZE
                                    } else {
                                        SW_RESTORE
                                    },
                                );
                                sleep(5 + (x >> 33) % 90);
                            }
                            sleep(dur + 350);
                            let want = if IsZoomed(h) != 0 {
                                "4/C7181212"
                            } else {
                                "2/00000000"
                            };
                            if r.last() != want {
                                bad += 1;
                                println!("   got {} want {want}", r.last());
                            }
                        }
                        let n = r.n();
                        sleep(1000);
                        println!(
                            "  fps={fps} dur={dur}: wrong final={bad}, idle calls/s={}",
                            r.n() - n
                        );
                        ShowWindow(h, SW_RESTORE);
                        r.quit();
                    }
                }
            }
            "conhook" => {
                unsafe extern "system" fn cb(
                    _: windows_sys::Win32::UI::Accessibility::HWINEVENTHOOK,
                    _: u32,
                    _: HWND,
                    _: i32,
                    _: i32,
                    _: u32,
                    _: u32,
                ) {
                }
                let pi = d.spawn("cmd.exe /k title probe", CREATE_NEW_CONSOLE);
                let h = wait_for("console", || find("ConsoleWindowClass"));
                sleep(700);
                for (n, x) in [("console", h), ("normal", host.wins[0])] {
                    let mut pid = 0;
                    let t = GetWindowThreadProcessId(x, &mut pid);
                    SetLastError(0);
                    let k = windows_sys::Win32::UI::Accessibility::SetWinEventHook(
                        EVENT_OBJECT_LOCATIONCHANGE,
                        EVENT_OBJECT_LOCATIONCHANGE,
                        null_mut(),
                        Some(cb),
                        0,
                        t,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    );
                    println!("  {n}: tid={t} hook={:?} err={}", k, GetLastError());
                }
                TerminateProcess(pi.hProcess, 0);
            }
            "guicon" => {
                let me = std::env::current_exe().unwrap();
                for cmd in [
                    "powershell.exe -NoProfile -NoExit -Command 1".to_string(),
                    format!("\"{}\" one", me.display()),
                    "cmd.exe /k title probe".to_string(),
                ] {
                    let r = Rig::new(d, exe, &cfgt("250", ""));
                    let pi = d.spawn(&cmd, CREATE_NEW_CONSOLE);
                    let h = wait_for("console", || find("ConsoleWindowClass"));
                    sleep(2500);
                    let mut pid = 0;
                    let t = GetWindowThreadProcessId(h, &mut pid);
                    let mut gi: GUITHREADINFO = std::mem::zeroed();
                    gi.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
                    println!(
                        "  {} tid={t} gui_thread={}",
                        cmd.rsplit('\\').next().unwrap(),
                        GetGUIThreadInfo(t, &mut gi)
                    );
                    r.act("tooltip activity first", 500, Some(noise), || ());
                    for _ in 0..2 {
                        r.act("maximize", 2500, None, || {
                            ShowWindowAsync(h, SW_MAXIMIZE);
                        });
                        r.act("  tooltip activity", 1000, Some(noise), || ());
                        r.act("restore", 1500, None, || {
                            ShowWindowAsync(h, SW_RESTORE);
                        });
                    }
                    TerminateProcess(pi.hProcess, 0);
                    wait_for("console gone", || {
                        find("ConsoleWindowClass").is_none().then_some(())
                    });
                    r.quit();
                }
            }
            "guiconlate" => {
                let me = std::env::current_exe().unwrap();
                for cmd in [
                    "powershell.exe -NoProfile -NoExit -Command 1".to_string(),
                    format!("\"{}\" one", me.display()),
                    "cmd.exe /k title probe".to_string(),
                ] {
                    let pi = d.spawn(&cmd, CREATE_NEW_CONSOLE);
                    let h = wait_for("console", || find("ConsoleWindowClass"));
                    sleep(2500);
                    let mut pid = 0;
                    let t = GetWindowThreadProcessId(h, &mut pid);
                    let mut gi: GUITHREADINFO = std::mem::zeroed();
                    gi.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
                    let r = Rig::new(d, exe, &cfgt("250", ""));
                    println!(
                        "  {} tid={t} gui_thread={}",
                        cmd.rsplit('\\').next().unwrap(),
                        GetGUIThreadInfo(t, &mut gi)
                    );
                    r.act("tooltip activity first", 500, Some(noise), || ());
                    for _ in 0..2 {
                        r.act("maximize", 2500, None, || {
                            ShowWindowAsync(h, SW_MAXIMIZE);
                        });
                        r.act("  tooltip activity", 1000, Some(noise), || ());
                        r.act("restore", 1500, None, || {
                            ShowWindowAsync(h, SW_RESTORE);
                        });
                    }
                    TerminateProcess(pi.hProcess, 0);
                    wait_for("console gone", || {
                        find("ConsoleWindowClass").is_none().then_some(())
                    });
                    r.quit();
                }
            }
            "conthreads" => {
                unsafe extern "system" fn cb(
                    _: windows_sys::Win32::UI::Accessibility::HWINEVENTHOOK,
                    e: u32,
                    h: HWND,
                    o: i32,
                    c: i32,
                    t: u32,
                    _: u32,
                ) {
                    let mut b = [0u16; 32];
                    GetClassNameW(h, b.as_mut_ptr(), 32);
                    if String::from_utf16_lossy(&b).starts_with("ConsoleW") {
                        println!("  event {e:X} obj={o} child={c} thread={t}  (GetWindowThreadProcessId says {})", GetWindowThreadProcessId(h, null_mut()));
                    }
                }
                let k = windows_sys::Win32::UI::Accessibility::SetWinEventHook(
                    1,
                    0x7fff_ffff,
                    null_mut(),
                    Some(cb),
                    0,
                    0,
                    0,
                );
                let pump = |ms: u64| {
                    let t = Instant::now();
                    let mut m: MSG = std::mem::zeroed();
                    while t.elapsed().as_millis() < ms as u128 {
                        while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                            DispatchMessageW(&m);
                        }
                        sleep(1);
                    }
                };
                let pi = d.spawn(
                    "powershell.exe -NoProfile -NoExit -Command 1",
                    CREATE_NEW_CONSOLE,
                );
                let h = wait_for("console", || {
                    pump(5);
                    find("ConsoleWindowClass")
                });
                pump(2500);
                println!("  -- maximize");
                ShowWindowAsync(h, SW_MAXIMIZE);
                pump(600);
                println!("  -- moved by another process");
                SetWindowPos(
                    h,
                    null_mut(),
                    50,
                    50,
                    500,
                    400,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                pump(500);
                windows_sys::Win32::UI::Accessibility::UnhookWinEvent(k);
                TerminateProcess(pi.hProcess, 0);
            }
            "churn" => {
                let r = Rig::new(d, exe, &cfgt("250", ""));
                let p = OpenProcess(PROCESS_QUERY_INFORMATION, 0, r.pid);
                let stat = |l: &str| {
                    let mut hc = 0;
                    GetProcessHandleCount(p, &mut hc);
                    println!(
                        "  {l}: handles={hc} user={} cycles={}M",
                        GetGuiResources(p, GR_USEROBJECTS),
                        cycles(p) / 1_000_000
                    );
                };
                stat("start");
                for round in 0..3 {
                    for _ in 0..40 {
                        let v: Vec<_> = (0..10).map(|_| { let dn = d.name.clone(); std::thread::spawn(move || {
                        let _ = dn; let desk = windows_sys::Win32::System::StationsAndDesktops::OpenDesktopW(w(&dn).as_ptr(), 0, 0, 0x1000_0000);
                        windows_sys::Win32::System::StationsAndDesktops::SetThreadDesktop(desk);
                        let h = mk(0, WS_OVERLAPPEDWINDOW | WS_VISIBLE, null_mut()); sleep(20); ShowWindow(h, SW_MAXIMIZE); sleep(5);
                        // thread exits without DestroyWindow
                    }) }).collect();
                        for t in v {
                            t.join().unwrap();
                        }
                    }
                    sleep(600);
                    stat(&format!("after {} threads", (round + 1) * 400));
                    println!("  style {}", r.last());
                }
                r.act("host maximize", 600, None, || {
                    ShowWindow(host.wins[0], SW_MAXIMIZE);
                });
                r.act("host restore", 600, None, || {
                    ShowWindow(host.wins[0], SW_RESTORE);
                });
                for i in 0..40 {
                    std::fs::write(&r.cfg, cfgt(if i % 2 == 0 { "0" } else { "250" }, "")).unwrap();
                    PostMessageW(r.app, WM_APP + 40, 0, 0);
                    sleep(60);
                }
                sleep(500);
                stat("after 40 keepalive 0/250 reloads");
                for (k, i) in [("250", 0), ("0", 1), ("250", 2)] {
                    std::fs::write(&r.cfg, cfgt(k, &format!("# {i}\n"))).unwrap();
                    sleep(600);
                    r.act(&format!("keepalive {k}: maximize"), 500, None, || {
                        ShowWindow(host.wins[0], SW_MAXIMIZE);
                    });
                    r.act(&format!("keepalive {k}: restore"), 500, None, || {
                        ShowWindow(host.wins[0], SW_RESTORE);
                    });
                }
                for i in 0..60 {
                    std::fs::write(
                        &r.cfg,
                        cfgt("250", "").replace(
                            "show_tray",
                            &format!("hot_reload = {}\nshow_tray", i % 2 == 1),
                        ),
                    )
                    .unwrap();
                    PostMessageW(r.app, WM_APP + 40, 0, 0);
                    sleep(40);
                }
                sleep(800);
                stat("after 60 hot_reload toggles");
                CloseHandle(p);
                r.quit();
            }
            "tray" => {
                let r = Rig::new(d, exe, &cfgt("250", ""));
                let h = host.wins[0];
                let cmd = |c: usize| {
                    PostMessageW(r.app, WM_COMMAND, c, 0);
                };
                let c = |n: &str| std::env::var(n).unwrap().parse::<usize>().unwrap();
                let (tm, op, dy) = (c("CMD_MAX"), c("CMD_OPAQUE"), c("CMD_DYN"));
                r.act("toggle maximized off", 400, None, || cmd(tm));
                r.act("maximize (off: no change)", 400, None, || {
                    ShowWindow(h, SW_MAXIMIZE);
                });
                r.act("toggle maximized on", 400, None, || cmd(tm));
                r.act("override opaque", 400, None, || cmd(op));
                r.act("restore during override", 400, None, || {
                    ShowWindow(h, SW_RESTORE);
                });
                r.act("dynamic", 400, None, || cmd(dy));
                r.act("maximize", 400, None, || {
                    ShowWindow(h, SW_MAXIMIZE);
                });
                r.act("hide", 400, None, || {
                    ShowWindow(h, SW_HIDE);
                });
                r.quit();
            }
            _ => panic!("unknown"),
        }
        DestroyWindow(noise);
    }
    drop(host);
}
unsafe extern "system" fn dp(h: HWND, m: u32, a: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, m, a, l)
}
pub fn one_window() {
    unsafe {
        let mut c: WNDCLASSW = std::mem::zeroed();
        let n = w("BenchOne");
        c.lpfnWndProc = Some(dp);
        c.lpszClassName = n.as_ptr();
        RegisterClassW(&c);
        CreateWindowExW(
            0,
            n.as_ptr(),
            n.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            9,
            9,
            300,
            200,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&m);
        }
    }
}
