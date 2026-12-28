//! Random window operations, logging the settled style after each. Same seed, same script, so
//! two builds must print identical logs.
use crate::{desk::*, trace};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Accessibility::NotifyWinEvent;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CONFIGS: [(&str, &str); 4] = [
    ("default", ""),
    ("fullscreen", "[states.fullscreen]\nenabled = true\nmode = \"opaque\"\ncolor = \"#112233\"\n"),
    ("rules", "[[rules]]\nclass = \"Static\"\nwhen = \"visible\"\nmode = \"opaque\"\ncolor = \"#445566\"\n[[rules]]\nclass = \"BenchWin\"\nwhen = \"maximized\"\nmode = \"blur\"\ncolor = \"#778899\"\nopacity = 0.5\n"),
    ("filters", "[filters]\nignore_classes = [\"BenchWin\"]\n"),
];

struct Rng(u64);
impl Rng {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

pub fn run(exe: &str, seed: u64, steps: usize, keep: &str) {
    let d = Desk::enter();
    for (name, extra) in CONFIGS {
        let host = d.spawn_host(2, 6, 60);
        let text = format!("[general]\nkeepalive_ms = {keep}\nshow_tray_icon = false\n[transitions]\nenabled = false\n{extra}");
        let (copy, cfg) = private_copy(exe, &text);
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
        std::thread::sleep(Duration::from_millis(400));
        let mut r = Rng(seed * 7919 + 1);
        let mut mine: Vec<HWND> = vec![];
        let c = w("Static");
        for step in 0..steps {
            let h = if !mine.is_empty() && r.next(3) == 0 {
                mine[r.next(mine.len())]
            } else {
                host.wins[r.next(host.wins.len())]
            };
            let op = r.next(15);
            unsafe {
                match op {
                    0..=2 => {
                        ShowWindow(h, SW_MAXIMIZE);
                    }
                    3..=4 => {
                        ShowWindow(h, SW_RESTORE);
                    }
                    5 => {
                        ShowWindow(h, SW_MINIMIZE);
                    }
                    6 => {
                        ShowWindow(h, SW_HIDE);
                    }
                    7 => {
                        ShowWindow(h, SW_SHOWNA);
                    }
                    8 => {
                        SetWindowPos(
                            h,
                            std::ptr::null_mut(),
                            r.next(300) as i32,
                            20,
                            500,
                            300,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                    9 => {
                        // new window, sometimes born maximized or as a tool window
                        let ex = if r.next(4) == 0 { WS_EX_TOOLWINDOW } else { 0 };
                        let st = WS_OVERLAPPEDWINDOW
                            | if r.next(2) == 0 { WS_VISIBLE } else { 0 }
                            | if r.next(3) == 0 { WS_MAXIMIZE } else { 0 };
                        mine.push(CreateWindowExW(
                            ex,
                            c.as_ptr(),
                            c.as_ptr(),
                            st,
                            0,
                            0,
                            300,
                            200,
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            std::ptr::null(),
                        ));
                    }
                    10 => {
                        if let Some(x) = mine.pop() {
                            DestroyWindow(x);
                        }
                    }
                    11 => {
                        // drag that ends maximized (snap to top) or restored
                        NotifyWinEvent(EVENT_SYSTEM_MOVESIZESTART, h, OBJID_WINDOW, 0);
                        if r.next(2) == 0 {
                            ShowWindow(h, SW_RESTORE);
                        }
                        for i in 0..20 {
                            SetWindowPos(
                                h,
                                std::ptr::null_mut(),
                                i * 3,
                                30,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                            );
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        let snap = r.next(2) == 0;
                        let late = r.next(2) == 0;
                        if snap && !late {
                            ShowWindow(h, SW_MAXIMIZE);
                        }
                        NotifyWinEvent(EVENT_SYSTEM_MOVESIZEEND, h, OBJID_WINDOW, 0);
                        if snap && late {
                            ShowWindow(h, SW_MAXIMIZE);
                        }
                    }
                    12 => {
                        SetWindowPos(
                            h,
                            std::ptr::null_mut(),
                            0,
                            0,
                            1920,
                            1080,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                    13 => {
                        // burst of flips faster than the debounce
                        for i in 0..7 {
                            ShowWindow(h, if i % 2 == 0 { SW_MAXIMIZE } else { SW_RESTORE });
                        }
                    }
                    _ => {
                        ShowWindow(h, SW_MAXIMIZE);
                        ShowWindow(h, SW_HIDE);
                        if r.next(2) == 0 {
                            ShowWindow(h, SW_SHOWNA);
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(110));
            let l = log.lock().unwrap();
            let mut bars: Vec<(usize, [u32; 4])> = vec![];
            for c in l.iter().rev() {
                if !bars.iter().any(|b| b.0 == c.hwnd) {
                    bars.push((c.hwnd, c.policy));
                }
            }
            bars.sort();
            println!(
                "{name} {step} op{op} {}",
                bars.iter()
                    .map(|b| format!("{}/{:X}/{:08X}", b.1[0], b.1[1], b.1[2]))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        for x in mine {
            unsafe {
                DestroyWindow(x);
            }
        }
        unsafe {
            PostMessageW(app, WM_APP + 41, 0, 0);
        }
        t.join().unwrap();
        drop(host);
        cleanup(&copy);
        wait_for("host exit", || find("BenchReady").is_none().then_some(()));
    }
}
