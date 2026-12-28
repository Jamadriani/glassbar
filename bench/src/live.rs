//! Drives the REAL desktop with real input. Only run with the user's go-ahead.
use crate::{desk::*, trace};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Accessibility::SetWinEventHook;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static WINS: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}
fn key(vk: u16, up: bool) {
    unsafe {
        let mut i: INPUT = std::mem::zeroed();
        i.r#type = INPUT_KEYBOARD;
        i.Anonymous.ki.wVk = vk;
        i.Anonymous.ki.dwFlags = if up { KEYEVENTF_KEYUP } else { 0 };
        SendInput(1, &i, std::mem::size_of::<INPUT>() as i32);
    }
}
fn chord(keys: &[u16]) {
    for &k in keys {
        key(k, false);
    }
    for &k in keys.iter().rev() {
        key(k, true);
    }
}
fn mouse(flags: u32, x: i32, y: i32) {
    unsafe {
        let mut i: INPUT = std::mem::zeroed();
        i.r#type = INPUT_MOUSE;
        i.Anonymous.mi.dx = (x * 65536 + 960) / 1920;
        i.Anonymous.mi.dy = (y * 65536 + 540) / 1080;
        i.Anonymous.mi.dwFlags = flags | MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE;
        SendInput(1, &i, std::mem::size_of::<INPUT>() as i32);
    }
}
fn click(x: i32, y: i32) {
    mouse(0, x, y);
    sleep(30);
    mouse(MOUSEEVENTF_LEFTDOWN, x, y);
    mouse(MOUSEEVENTF_LEFTUP, x, y);
}
unsafe extern "system" fn proc(h: HWND, m: u32, a: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, m, a, l)
}
fn windows() {
    std::thread::spawn(|| unsafe {
        let n = w("GBTest");
        let mut c: WNDCLASSW = std::mem::zeroed();
        c.lpfnWndProc = Some(proc);
        c.hbrBackground = 6 as _;
        c.lpszClassName = n.as_ptr();
        RegisterClassW(&c);
        for (i, slot) in WINS.iter().enumerate() {
            let h = CreateWindowExW(
                WS_EX_TOPMOST,
                n.as_ptr(),
                w("GlassBar test window").as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                200 + 750 * i as i32,
                250,
                700,
                400,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            slot.store(h as usize, Relaxed);
        }
        let me = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null());
        SetWinEventHook(
            EVENT_OBJECT_LOCATIONCHANGE,
            EVENT_OBJECT_LOCATIONCHANGE,
            me,
            Some(stamp),
            GetCurrentProcessId(),
            0,
            WINEVENT_INCONTEXT,
        );
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&m);
        }
    });
}
/// Average colour of an empty-ish part of the taskbar, as really shown on screen.
fn pixels(save: Option<&str>) -> [u32; 3] {
    unsafe {
        let (sw, sh) = (1920, 40);
        let s = GetDC(null_mut());
        let m = CreateCompatibleDC(s);
        let b = CreateCompatibleBitmap(s, sw, sh);
        let old = SelectObject(m, b);
        BitBlt(m, 0, 0, sw, sh, s, 0, 1040, SRCCOPY);
        SelectObject(m, old);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = 40;
        bi.bmiHeader.biWidth = sw;
        bi.bmiHeader.biHeight = sh;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        let mut px = vec![0u8; (sw * sh * 4) as usize];
        GetDIBits(
            m,
            b,
            0,
            sh as u32,
            px.as_mut_ptr() as _,
            &mut bi,
            DIB_RGB_COLORS,
        );
        DeleteObject(b);
        DeleteDC(m);
        ReleaseDC(null_mut(), s);
        if let Some(f) = save {
            let mut o = b"BM".to_vec();
            o.extend(((54 + px.len()) as u32).to_le_bytes());
            o.extend([0; 4]);
            o.extend(54u32.to_le_bytes());
            o.extend(std::slice::from_raw_parts(
                &bi.bmiHeader as *const _ as *const u8,
                40,
            ));
            o.extend(&px);
            std::fs::write(f, o).unwrap();
        }
        let mut t = [0u32; 3];
        for y in 0..sh {
            for x in 1000..1300 {
                let i = ((y * sw + x) * 4) as usize;
                for k in 0..3 {
                    t[k] += px[i + 2 - k] as u32;
                }
            }
        }
        t.map(|v| v / (300 * sh) as u32)
    }
}

struct Rig {
    log: trace::Log,
    app: HWND,
    proc: HANDLE,
    t: Option<std::thread::JoinHandle<()>>,
    i0: Instant,
    q0: i64,
    hz: i64,
    out: String,
    bad: std::cell::Cell<u32>,
}
impl Rig {
    fn new(exe: &str, cfg: &str, out: &str) -> Self {
        assert!(
            find("GlassBar_ControlWindow_Class").is_none(),
            "a GlassBar is still running"
        );
        let path = std::env::temp_dir().join("glassbar-live.toml");
        std::fs::write(&path, cfg).unwrap();
        let log: trace::Log = Arc::new(Mutex::new(vec![]));
        let (cmd, l2) = (
            format!("\"{exe}\" --config \"{}\"", path.display()),
            log.clone(),
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let t = std::thread::spawn(move || {
            let pi = Desk {
                name: "WinSta0\\Default".into(),
            }
            .spawn(&cmd, DEBUG_ONLY_THIS_PROCESS);
            tx.send(pi.hProcess as usize).unwrap();
            trace::pump(pi, l2);
        });
        let proc = rx.recv().unwrap() as HANDLE;
        let app = wait_for("GlassBar", || find("GlassBar_ControlWindow_Class"));
        sleep(1500);
        let mut hz = 0;
        unsafe { windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut hz) };
        Rig {
            log,
            app,
            proc,
            t: Some(t),
            i0: Instant::now(),
            q0: qpc(),
            hz,
            out: out.into(),
            bad: 0.into(),
        }
    }
    fn last(&self) -> String {
        self.log.lock().unwrap().last().map_or("none".into(), |c| {
            format!("{}/{:08X}", c.policy[0], c.policy[2])
        })
    }
    /// Do something, then check the settled style and return ms to the first style change.
    fn step(&self, what: &str, want: &str, own: Option<HWND>, f: impl FnOnce()) -> Option<f64> {
        let before = self.log.lock().unwrap().last().map(|c| c.policy);
        let from = self.log.lock().unwrap().len();
        if let Some(h) = own {
            unsafe { RemovePropW(h, w("t").as_ptr()) };
        }
        let t0 = Instant::now();
        f();
        sleep(1100);
        let hit = self.log.lock().unwrap()[from..]
            .iter()
            .find(|c| Some(c.policy) != before)
            .map(|c| c.at);
        let ms = hit.map(
            |h| match own.map(|w1| unsafe { GetPropW(w1, w("t").as_ptr()) } as i64) {
                Some(s) if s != 0 => {
                    ((h - self.i0).as_secs_f64() - (s - self.q0) as f64 / self.hz as f64) * 1e3
                }
                _ => h.saturating_duration_since(t0).as_secs_f64() * 1e3,
            },
        );
        let got = self.last();
        let ok = got == want;
        if !ok {
            self.bad.set(self.bad.get() + 1);
        }
        println!(
            "  {} {what:<34} {got:<12} first change {:<10} screen {:?}",
            if ok { "ok  " } else { "FAIL" },
            ms.map_or("-".into(), |m| format!("{m:.2} ms")),
            pixels(None)
        );
        ms
    }
    fn shot(&self, name: &str) {
        pixels(Some(&format!("{}-{name}.bmp", self.out)));
    }
    fn end(mut self) {
        unsafe { PostMessageW(self.app, WM_APP + 41, 0, 0) };
        self.t.take().unwrap().join().unwrap();
        println!("  wrong states: {}", self.bad.get());
    }
}

const CLEAR: &str = "2/00000000";
const MAXED: &str = "4/C7181212";
const START: &str = "4/D61E1616";
const TASKS: &str = "3/A6161010";

/// Puts the user's window and cursor back even if a check panics.
struct Restore(Vec<HWND>, POINT);
impl Drop for Restore {
    fn drop(&mut self) {
        for k in [VK_LWIN, VK_SHIFT, VK_CONTROL] {
            key(k, true);
        }
        unsafe {
            for s in &WINS {
                PostMessageW(s.load(Relaxed) as HWND, WM_CLOSE, 0, 0);
            }
            for &h in &self.0 {
                ShowWindow(h, SW_SHOWMAXIMIZED);
                SetForegroundWindow(h);
            }
            SetCursorPos(self.1.x, self.1.y);
        }
        sleep(300);
    }
}

unsafe extern "system" fn maximized(h: HWND, l: LPARAM) -> BOOL {
    let mut cloaked = 0u32;
    windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute(h, 14, &mut cloaked as *mut _ as _, 4);
    if IsWindowVisible(h) != 0 && IsZoomed(h) != 0 && IsIconic(h) == 0 && cloaked == 0 {
        (*(l as *mut Vec<HWND>)).push(h);
    }
    1
}

pub fn run(exe: &str, out: &str) {
    unsafe {
        let mut users: Vec<HWND> = vec![];
        EnumWindows(Some(maximized), &mut users as *mut _ as isize);
        let mut p: POINT = std::mem::zeroed();
        GetCursorPos(&mut p);
        println!(
            "== {exe}\n  (minimizing {} maximized window(s) for the test)",
            users.len()
        );
        let _restore = Restore(users.clone(), p);
        for &h in &users {
            ShowWindow(h, SW_MINIMIZE);
        }
        windows();
        let a = wait_for("window", || {
            (WINS[1].load(Relaxed) != 0).then(|| WINS[0].load(Relaxed) as HWND)
        });
        let b = WINS[1].load(Relaxed) as HWND;
        sleep(700);

        let r = Rig::new(exe, "", out);
        click(500, 265);
        sleep(600);
        r.step("desktop, nothing maximized", CLEAR, None, || ());
        r.shot("clear");
        let sys = |h: HWND, c: u32| {
            PostMessageW(h, WM_SYSCOMMAND, c as usize, 0);
        };
        let mut react = vec![];
        for i in 0..16 {
            let (l, want, c) = if i % 2 == 0 {
                ("maximize", MAXED, SC_MAXIMIZE)
            } else {
                ("restore", CLEAR, SC_RESTORE)
            };
            react.extend(r.step(l, want, Some(a), || sys(a, c)));
            if i == 0 {
                r.shot("maximized");
            }
        }
        react.sort_by(f64::total_cmp);
        println!(
            "  REACTION median {:.3} ms  worst {:.3} ms  n={}",
            react[react.len() / 2],
            react[react.len() - 1],
            react.len()
        );
        for i in 0..2 {
            r.step("open Start", START, None, || chord(&[VK_LWIN]));
            if i == 0 {
                r.shot("start");
            }
            r.step("close Start", CLEAR, None, || chord(&[VK_ESCAPE]));
            r.step("open Search", START, None, || chord(&[VK_LWIN, VK_S]));
            r.step("close Search", CLEAR, None, || chord(&[VK_ESCAPE]));
            r.step("open Task View", TASKS, None, || chord(&[VK_LWIN, VK_TAB]));
            r.step("close Task View", CLEAR, None, || chord(&[VK_ESCAPE]));
        }
        // Real mouse: plain movement, a real title-bar drag, snap to top, and pull off again.
        let cost = |l: &str, f: &dyn Fn()| {
            sleep(600);
            let c = cycles(r.proc);
            sleep(2000);
            let idle = (cycles(r.proc) - c) as f64 / 2000.0;
            let (c, t) = (cycles(r.proc), Instant::now());
            f();
            sleep(400);
            println!(
                "  CPU {l:<32} {:>8.0} kilocycles above idle",
                ((cycles(r.proc) - c) as f64 - idle * t.elapsed().as_secs_f64() * 1e3) / 1e3
            );
        };
        let glide = |x0: i32, y0: i32| {
            for i in 0..1000 {
                let q = i as f64 / 60.0;
                mouse(
                    0,
                    x0 + (q.sin() * 90.0) as i32,
                    y0 + (q.cos() * 50.0) as i32,
                );
                let t = Instant::now();
                while t.elapsed().as_micros() < 2000 {
                    std::hint::spin_loop();
                }
            }
        };
        cost("mouse moving, 1000 steps", &|| glide(960, 800));
        sleep(300);
        let mut rc: RECT = std::mem::zeroed();
        GetWindowRect(a, &mut rc);
        let (tx, ty) = (rc.left + 300, rc.top + 15);
        cost("real window drag, 1000 steps", &|| {
            mouse(0, tx, ty);
            sleep(50);
            mouse(MOUSEEVENTF_LEFTDOWN, tx, ty);
            sleep(50);
            glide(tx, ty);
            mouse(MOUSEEVENTF_LEFTUP, tx, ty);
        });
        GetWindowRect(a, &mut rc);
        let (tx, ty) = (rc.left + 300, rc.top + 15);
        let drag = |x0: i32, y0: i32, x1: i32, y1: i32| {
            mouse(0, x0, y0);
            sleep(50);
            mouse(MOUSEEVENTF_LEFTDOWN, x0, y0);
            for i in 1..=30 {
                mouse(0, x0 + (x1 - x0) * i / 30, y0 + (y1 - y0) * i / 30);
                sleep(10);
            }
            sleep(200);
            mouse(MOUSEEVENTF_LEFTUP, x1, y1);
        };
        r.step("drag to top (snap maximize)", MAXED, None, || {
            drag(tx, ty, 900, 0)
        });
        r.step("drag off top (restore)", CLEAR, None, || {
            drag(900, 8, 700, 300)
        });
        r.step("Win+Up", MAXED, None, || chord(&[VK_LWIN, VK_UP]));
        r.step("minimize while maximized", CLEAR, None, || {
            sys(a, SC_MINIMIZE)
        });
        r.step("bring it back", MAXED, None, || sys(a, SC_RESTORE));
        r.step("restore", CLEAR, None, || sys(a, SC_RESTORE));
        r.end();

        println!("  -- focus rule: opaque red while the test window has focus");
        let r = Rig::new(exe, "[[rules]]\nclass = \"GBTest\"\nwhen = \"focused\"\nmode = \"opaque\"\ncolor = \"#AA2020\"\n", out);
        const RED: &str = "1/FF2020AA";
        click(960 + 200, 265);
        sleep(500);
        for _ in 0..3 {
            r.step("focus the taskbar", CLEAR, None, || chord(&[VK_LWIN, VK_T]));
            r.step("focus the test window", RED, None, || click(1160, 265));
        }
        r.shot("red");
        r.step("close it by keyboard (other has focus)", RED, None, || {
            PostMessageW(b, WM_CLOSE, 0, 0);
        });
        r.end();
    }
}
