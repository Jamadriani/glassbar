use crate::desk::*;
use crate::trace;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Accessibility::NotifyWinEvent;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CONFIG: &str =
    "[general]\npriority = \"PRIO\"\nkeepalive_ms = KEEP\nshow_tray_icon = false\n";
const APP: &str = "GlassBar_ControlWindow_Class";
const QUIT: u32 = WM_APP + 41;

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}
fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Pace `n` calls at roughly `hz` without depending on timer resolution.
fn paced(n: usize, hz: u64, mut f: impl FnMut(usize)) {
    let gap = Duration::from_nanos(1_000_000_000 / hz);
    let mut next = Instant::now();
    for i in 0..n {
        f(i);
        next += gap;
        while Instant::now() < next {
            std::hint::spin_loop();
        }
    }
}

fn quit(app: HWND, pi: &PROCESS_INFORMATION) {
    unsafe {
        PostMessageW(app, QUIT, 0, 0);
        assert_eq!(
            WaitForSingleObject(pi.hProcess, 5000),
            0,
            "GlassBar did not exit"
        );
    }
}

pub fn cpu(exe: &str, visible: usize, hidden: usize) {
    let d = Desk::enter();
    let host = d.spawn_host(1, visible, hidden);
    let win = host.wins[visible / 2];
    let child = unsafe { GetWindow(host.wins[0], GW_CHILD) };
    println!("{exe}  visible={visible} hidden={hidden}   (kilocycles above idle, median of 5)");
    let (copy, cfg) = private_copy(
        exe,
        &CONFIG
            .replace(
                "PRIO",
                &std::env::var("PRIO").unwrap_or("below_normal".into()),
            )
            .replace("KEEP", "250"),
    );
    let pi = d.spawn(
        &format!("\"{}\" --config \"{}\"", copy.display(), cfg.display()),
        0,
    );
    let app = wait_for("GlassBar", || find(APP));
    sleep(1500);
    // Idle rate first; every scenario below has it subtracted.
    let mut idle: Vec<f64> = (0..5)
        .map(|_| {
            let a = cycles(pi.hProcess);
            sleep(2000);
            (cycles(pi.hProcess) - a) as f64 / 2e6
        })
        .collect();
    let idle = median(&mut idle);
    println!("  {:<44} {idle:>12.1} per ms", "idle, default keepalive");
    let run = |label: &str, n: usize, f: &dyn Fn()| {
        let mut v: Vec<f64> = (0..5)
            .map(|_| {
                let (a, t) = (cycles(pi.hProcess), Instant::now());
                f();
                sleep(400); // let trailing timers and the burst guard finish
                (cycles(pi.hProcess) - a) as f64 / 1000.0
                    - idle * t.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        let m = median(&mut v);
        println!(
            "  {label:<44} {m:>12.0} total {:>9.2} per event",
            m / n as f64
        );
    };
    let mv = |h: HWND, i: usize| unsafe {
        SetWindowPos(
            h,
            std::ptr::null_mut(),
            100 + (i % 300) as i32,
            100,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    };
    unsafe {
        run("user drags a window, 1000 moves @500Hz", 1000, &|| {
            NotifyWinEvent(EVENT_SYSTEM_MOVESIZESTART, win, OBJID_WINDOW, 0);
            paced(1000, 500, |i| mv(win, i));
            NotifyWinEvent(EVENT_SYSTEM_MOVESIZEEND, win, OBJID_WINDOW, 0);
        });
        if std::env::var("DRAG_ONLY").is_ok() {
            quit(app, &pi);
            cleanup(&copy);
            return;
        }
        run("app moves its own window, 1000 @500Hz", 1000, &|| {
            paced(1000, 500, |i| mv(win, i))
        });
        let c = w("Static");
        let tool = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            c.as_ptr(),
            c.as_ptr(),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            9,
            9,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        run("overlay/tooltip window moves, 1000 @500Hz", 1000, &|| {
            paced(1000, 500, |i| mv(tool, i))
        });
        DestroyWindow(tool);
        run("caret events, 1000 @500Hz", 1000, &|| {
            paced(1000, 500, |_| {
                NotifyWinEvent(EVENT_OBJECT_LOCATIONCHANGE, win, OBJID_CARET, 0)
            })
        });
        run("child window moves, 1000 @500Hz", 1000, &|| {
            paced(1000, 500, |i| mv(child, i))
        });
        run("popup show/hide, 200 @50Hz", 200, &|| {
            paced(200, 50, |i| {
                ShowWindow(
                    win,
                    if i % 2 == 0 {
                        SW_HIDE
                    } else {
                        SW_SHOWNOACTIVATE
                    },
                );
            })
        });
        run("maximize/restore, 40 @4Hz", 40, &|| {
            paced(40, 4, |i| {
                ShowWindow(win, if i % 2 == 0 { SW_MAXIMIZE } else { SW_RESTORE });
            })
        });
    }
    quit(app, &pi);
    cleanup(&copy);
}

static SEEN: Mutex<Option<Instant>> = Mutex::new(None);
static WATCH: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Measuring threads must not compete with the load they measure.
fn urgent() {
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
    }
}

/// Spin on the window's own maximized flag: the earliest instant the change exists at all.
fn observer() {
    use std::sync::atomic::Ordering::Relaxed;
    std::thread::spawn(|| {
        urgent();
        loop {
            let h = WATCH.swap(0, Relaxed);
            if h == 0 {
                sleep(1);
                continue;
            }
            let was = unsafe { IsZoomed(h as HWND) };
            while unsafe { IsZoomed(h as HWND) } == was {
                std::hint::spin_loop();
            }
            *SEEN.lock().unwrap() = Some(Instant::now());
        }
    });
}

pub fn latency(exe: &str, visible: usize, hidden: usize, reps: usize, busy: usize) {
    let d = Desk::enter();
    let host = d.spawn_host(1, visible, hidden);
    let win = host.wins[visible / 2];
    let (copy, cfg) = private_copy(
        exe,
        &CONFIG
            .replace(
                "PRIO",
                &std::env::var("PRIO").unwrap_or("below_normal".into()),
            )
            .replace("KEEP", "250"),
    );
    let log: trace::Log = Arc::new(Mutex::new(vec![]));
    let (cmd, l2, name) = (
        format!("\"{}\" --config \"{}\"", copy.display(), cfg.display()),
        log.clone(),
        d.name.clone(),
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let t = std::thread::spawn(move || {
        let pi = Desk { name }.spawn(&cmd, DEBUG_ONLY_THIS_PROCESS);
        tx.send((pi.hProcess as usize, pi.hThread as usize))
            .unwrap();
        urgent();
        trace::pump(pi, l2);
    });
    let _ = rx.recv();
    let app = wait_for("GlassBar", || find(APP));
    sleep(700);
    let (mut first, mut last, mut frames) = (vec![], vec![], vec![]);
    let mut react = vec![];
    let mut own = vec![];
    let (i0, q0, mut hz) = (Instant::now(), qpc(), 0i64);
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut hz) };
    observer();
    sleep(100);
    urgent();
    unsafe {
        SetPriorityClass(host.pi.hProcess, HIGH_PRIORITY_CLASS);
    }
    for _ in 0..busy {
        std::thread::spawn(|| {
            unsafe {
                SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL);
            }
            loop {
                std::hint::spin_loop();
            }
        });
    }
    let mut shown = false;
    for i in 0..reps {
        let before = log
            .lock()
            .unwrap()
            .last()
            .expect("no styling calls seen")
            .policy;
        let from = log.lock().unwrap().len();
        sleep(7 * (i as u64 % 5)); // vary phase against timers
        *SEEN.lock().unwrap() = None;
        WATCH.store(win as usize, std::sync::atomic::Ordering::Relaxed);
        unsafe {
            RemovePropW(win, w("t").as_ptr());
        }
        sleep(6);
        let t0 = Instant::now();
        // The app maximizes itself on its own thread, like a click on its caption button.
        unsafe {
            PostMessageW(
                win,
                WM_SYSCOMMAND,
                if i % 2 == 0 { SC_MAXIMIZE } else { SC_RESTORE } as usize,
                0,
            );
        }
        sleep(700);
        // Starved builds can take seconds. Wait for the change, then for the fade to end.
        while t0.elapsed().as_secs() < 15
            && !log.lock().unwrap()[from..]
                .iter()
                .any(|c| c.at >= t0 && c.policy != before)
        {
            sleep(20);
        }
        if t0.elapsed().as_secs() >= 15 {
            println!("{exe} busy_threads={busy}\n  NO REACTION within 15 s (toggle {i})");
            unsafe {
                TerminateProcess(host.pi.hProcess, 0);
            }
            std::process::exit(1);
        }
        if t0.elapsed().as_millis() > 760 {
            sleep(500);
        }
        let calls: Vec<_> = log.lock().unwrap()[from..]
            .iter()
            .filter(|c| c.at >= t0)
            .copied()
            .collect();
        let end = calls.last().expect("no calls").policy;
        assert_ne!(end, before, "state did not change");
        if !shown {
            shown = true;
            println!("  one maximize: {}", {
                let mut p = before;
                calls
                    .iter()
                    .filter(|c| {
                        let n = c.policy != p;
                        p = c.policy;
                        n
                    })
                    .map(|c| {
                        format!(
                            "{:.1}ms:{}/{:08X}",
                            (c.at - t0).as_secs_f64() * 1e3,
                            c.policy[0],
                            c.policy[2]
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("  ")
            });
        }
        let ms = |c: &trace::Call| (c.at - t0).as_secs_f64() * 1000.0;
        first.push(ms(calls.iter().find(|c| c.policy != before).unwrap()));
        last.push(ms(calls.iter().find(|c| c.policy == end).unwrap()));
        let seen = SEEN.lock().unwrap().expect("observer saw nothing");
        let hit = calls.iter().find(|c| c.policy != before).unwrap().at;
        react.push(
            if hit > seen {
                (hit - seen).as_secs_f64()
            } else {
                -(seen - hit).as_secs_f64()
            } * 1000.0,
        );
        let sent = unsafe { GetPropW(win, w("t").as_ptr()) } as i64;
        assert!(sent > q0, "no event stamp");
        own.push(((hit - i0).as_secs_f64() - (sent - q0) as f64 / hz as f64) * 1000.0);
        let mut p = before;
        frames.push(
            calls
                .iter()
                .filter(|c| {
                    let n = c.policy != p;
                    p = c.policy;
                    n
                })
                .count() as f64,
        );
    }
    let max = |v: &[f64]| v.iter().copied().fold(0.0, f64::max);
    println!("{exe}  visible={visible} hidden={hidden} reps={reps} busy_threads={busy}");
    println!(
        "  first visible change  median {:.2} ms  worst {:.2} ms",
        median(&mut first),
        max(&first)
    );
    println!(
        "  ..after window changed median {:.2} ms  worst {:.2} ms",
        median(&mut react),
        max(&react)
    );
    println!(
        "  ..after Windows' event   median {:.3} ms  worst {:.2} ms",
        median(&mut own),
        max(&own)
    );
    println!(
        "  finished              median {:.2} ms  worst {:.2} ms",
        median(&mut last),
        max(&last)
    );
    println!("  distinct frames       median {}", median(&mut frames));
    unsafe {
        PostMessageW(app, QUIT, 0, 0);
    }
    t.join().unwrap();
    cleanup(&copy);
}

/// Idle cost of several builds, interleaved so clock-speed drift hits them all equally.
pub fn idle(exes: &[String]) {
    let d = Desk::enter();
    let _host = d.spawn_host(1, 12, 198);
    for keep in ["250", "0"] {
        let mut out: Vec<Vec<f64>> = vec![vec![]; exes.len()];
        for _ in 0..5 {
            for (i, exe) in exes.iter().enumerate() {
                let (copy, cfg) = private_copy(
                    exe,
                    &CONFIG
                        .replace(
                            "PRIO",
                            &std::env::var("PRIO").unwrap_or("below_normal".into()),
                        )
                        .replace("KEEP", keep),
                );
                let pi = d.spawn(
                    &format!("\"{}\" --config \"{}\"", copy.display(), cfg.display()),
                    0,
                );
                let app = wait_for("GlassBar", || find(APP));
                sleep(1500);
                let a = cycles(pi.hProcess);
                sleep(6000);
                out[i].push((cycles(pi.hProcess) - a) as f64 / 6000.0);
                quit(app, &pi);
                cleanup(&copy);
            }
        }
        for (i, exe) in exes.iter().enumerate() {
            let raw = format!("{:.0?}", out[i]);
            println!(
                "keepalive {keep:>3}  {exe:<28} {:>8.0} kilocycles/s... raw/ms {raw}",
                median(&mut out[i])
            );
        }
    }
}

/// Launch to first styled taskbar, a command-line call, and config save to applied.
pub fn startup(exes: &[String]) {
    urgent();
    let d = Desk::enter();
    let _host = d.spawn_host(1, 12, 198);
    let mut out: Vec<[Vec<f64>; 3]> = exes.iter().map(|_| Default::default()).collect();
    for _ in 0..7 {
        for (i, exe) in exes.iter().enumerate() {
            let tray = if std::env::var("SLOW_TRAY").is_ok() {
                "true"
            } else {
                "false"
            };
            let text = CONFIG
                .replace("icon = false", &format!("icon = {tray}"))
                .replace("PRIO", "below_normal")
                .replace("KEEP", "250");
            let (copy, cfg) = private_copy(exe, &text);
            let log: trace::Log = Arc::new(Mutex::new(vec![]));
            let (cmd, l2, name) = (
                format!("\"{}\" --config \"{}\"", copy.display(), cfg.display()),
                log.clone(),
                d.name.clone(),
            );
            let t0 = Instant::now();
            let t = std::thread::spawn(move || {
                urgent();
                let pi = Desk { name }.spawn(&cmd, DEBUG_ONLY_THIS_PROCESS);
                trace::pump(pi, l2);
            });
            let app = wait_for("GlassBar", || find(APP));
            sleep(
                600 + std::env::var("SLOW_TRAY")
                    .ok()
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0)
                    * 2,
            );
            let ms = |c: &trace::Call, t: Instant| (c.at - t).as_secs_f64() * 1e3;
            out[i][0].push(ms(&log.lock().unwrap()[0], t0));
            let before = log.lock().unwrap().last().unwrap().policy;
            let t1 = Instant::now();
            std::fs::write(
                &cfg,
                format!("{text}[states.default]\nmode = \"blur\"\ncolor = \"#123456\"\n"),
            )
            .unwrap();
            sleep(500);
            out[i][1].push(ms(
                log.lock()
                    .unwrap()
                    .iter()
                    .find(|c| c.at > t1 && c.policy != before)
                    .expect("reload"),
                t1,
            ));
            let before = log.lock().unwrap().last().unwrap().policy;
            let t2 = Instant::now();
            let pi = d.spawn(&format!("\"{}\" --preset opaque", copy.display()), 0);
            unsafe {
                WaitForSingleObject(pi.hProcess, 5000);
            }
            sleep(400);
            out[i][2].push(ms(
                log.lock()
                    .unwrap()
                    .iter()
                    .find(|c| c.at > t2 && c.policy != before)
                    .expect("preset"),
                t2,
            ));
            unsafe {
                PostMessageW(app, QUIT, 0, 0);
            }
            t.join().unwrap();
            cleanup(&copy);
        }
    }
    for (i, exe) in exes.iter().enumerate() {
        println!("{exe:<28} launch to styled {:.1} ms   config save to applied {:.1} ms   --preset to applied {:.1} ms", median(&mut out[i][0]), median(&mut out[i][1]), median(&mut out[i][2]));
    }
}
