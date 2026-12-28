//! Hidden desktop, fake shell windows and process helpers.
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::StationsAndDesktops::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::System::WindowsProgramming::QueryProcessCycleTime;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub struct Desk {
    pub name: String,
}

impl Desk {
    /// Create a private desktop and move this thread onto it.
    pub fn enter() -> Self {
        let name = format!("glassbar-bench-{}", std::process::id());
        unsafe {
            let d = CreateDesktopW(w(&name).as_ptr(), null(), null(), 0, 0x1000_0000, null());
            assert!(!d.is_null(), "CreateDesktop failed {}", GetLastError());
            assert!(
                SetThreadDesktop(d) != 0,
                "SetThreadDesktop failed {}",
                GetLastError()
            );
        }
        Self { name }
    }

    pub fn spawn(&self, cmd: &str, flags: u32) -> PROCESS_INFORMATION {
        unsafe {
            let mut si: STARTUPINFOW = zeroed();
            si.cb = size_of::<STARTUPINFOW>() as u32;
            let mut desk = w(&self.name);
            si.lpDesktop = desk.as_mut_ptr();
            let mut pi: PROCESS_INFORMATION = zeroed();
            let ok = CreateProcessW(
                null(),
                w(cmd).as_mut_ptr(),
                null(),
                null(),
                0,
                flags,
                null(),
                null(),
                &si,
                &mut pi,
            );
            assert!(ok != 0, "spawn {cmd}: {}", GetLastError());
            pi
        }
    }

    pub fn spawn_host(&self, bars: usize, visible: usize, hidden: usize) -> Host {
        let me = std::env::current_exe().unwrap();
        let pi = self.spawn(
            &format!("\"{}\" host {bars} {visible} {hidden}", me.display()),
            CREATE_NO_WINDOW,
        );
        let done = wait_for("host", || find("BenchReady"));
        let mut wins: Vec<HWND> = vec![];
        unsafe { EnumWindows(Some(collect_bench), &mut wins as *mut _ as isize) };
        wins.reverse();
        assert_eq!(wins.len(), visible);
        Host {
            pi,
            wins,
            _ready: done,
        }
    }
}

pub struct Host {
    pub pi: PROCESS_INFORMATION,
    pub wins: Vec<HWND>,
    _ready: HWND,
}
impl Drop for Host {
    fn drop(&mut self) {
        unsafe {
            TerminateProcess(self.pi.hProcess, 0);
        }
    }
}

unsafe extern "system" fn collect_bench(h: HWND, l: LPARAM) -> BOOL {
    let mut b = [0u16; 64];
    let n = GetClassNameW(h, b.as_mut_ptr(), 64) as usize;
    if String::from_utf16_lossy(&b[..n]) == "BenchWin" && IsWindowVisible(h) != 0 {
        (*(l as *mut Vec<HWND>)).push(h);
    }
    1
}

pub fn find(class: &str) -> Option<HWND> {
    let h = unsafe { FindWindowW(w(class).as_ptr(), null()) };
    (!h.is_null()).then_some(h)
}

pub fn wait_for<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let t = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(
            t.elapsed() < Duration::from_secs(20),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Copy the exe with its single-instance mutex renamed, so it can run beside a live GlassBar.
pub fn private_copy(exe: &str, config: &str) -> (PathBuf, PathBuf) {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "glassbar-bench-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mut bytes = std::fs::read(exe).expect("exe");
    let needle = b"GlassBar_SingleInstance_v1";
    let mut hits = 0;
    for i in 0..bytes.len() - needle.len() {
        if &bytes[i..i + needle.len()] == needle {
            bytes[i..i + 8].copy_from_slice(format!("B{:07x}", std::process::id()).as_bytes());
            hits += 1;
        }
    }
    if hits == 0 {
        let wide: Vec<u8> = needle.iter().flat_map(|&b| [b, 0]).collect();
        for i in 0..bytes.len() - wide.len() {
            if bytes[i..i + wide.len()] == wide[..] {
                bytes[i] = b'X';
                hits += 1;
            }
        }
    }
    assert!(
        hits > 0,
        "mutex name not found; refusing to run against a live instance"
    );
    let out = dir.join("glassbar.exe");
    std::fs::write(&out, bytes).unwrap();
    let cfg = dir.join("bench.toml");
    std::fs::write(&cfg, config).unwrap();
    (out, cfg)
}

pub fn cleanup(exe: &Path) {
    let _ = std::fs::remove_dir_all(exe.parent().unwrap());
}

pub fn cycles(p: HANDLE) -> u64 {
    let mut c = 0;
    unsafe { QueryProcessCycleTime(p, &mut c) };
    c
}

unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Stand in for an Explorer that is slow to accept tray icons.
    if m == WM_COPYDATA {
        if let Some(ms) = std::env::var("SLOW_TRAY").ok().and_then(|s| s.parse().ok()) {
            std::thread::sleep(Duration::from_millis(ms));
        }
    }
    DefWindowProcW(h, m, wp, lp)
}

unsafe fn class(name: &str) {
    let n = w(name);
    let mut c: WNDCLASSW = zeroed();
    c.lpfnWndProc = Some(proc);
    c.lpszClassName = n.as_ptr();
    RegisterClassW(&c);
}
unsafe fn make(cls: &str, ex: u32, style: u32, r: [i32; 4], parent: HWND) -> HWND {
    let h = CreateWindowExW(
        ex,
        w(cls).as_ptr(),
        w(cls).as_ptr(),
        style,
        r[0],
        r[1],
        r[2],
        r[3],
        parent,
        null_mut(),
        null_mut(),
        null::<c_void>(),
    );
    assert!(!h.is_null());
    h
}

pub fn qpc() -> i64 {
    let mut v = 0;
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut v) };
    v
}

/// Runs in-context, synchronously, at the exact moment Windows generates the event.
pub unsafe extern "system" fn stamp(
    _: windows_sys::Win32::UI::Accessibility::HWINEVENTHOOK,
    _: u32,
    h: HWND,
    obj: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if obj == OBJID_WINDOW && GetPropW(h, w("t").as_ptr()).is_null() {
        SetPropW(h, w("t").as_ptr(), qpc() as _);
    }
}

pub fn host(bars: usize, visible: usize, hidden: usize) {
    unsafe {
        for c in [
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "BenchWin",
            "BenchHidden",
            "BenchReady",
            "BenchChild",
        ] {
            class(c);
        }
        for i in 0..bars {
            make(
                if i == 0 {
                    "Shell_TrayWnd"
                } else {
                    "Shell_SecondaryTrayWnd"
                },
                WS_EX_TOOLWINDOW,
                WS_POPUP | WS_VISIBLE,
                [0, 1040, 1920, 40],
                null_mut(),
            );
        }
        for _ in 0..hidden {
            make(
                "BenchHidden",
                0,
                WS_OVERLAPPEDWINDOW,
                [0, 0, 100, 100],
                null_mut(),
            );
        }
        for i in 0..visible {
            let h = make(
                "BenchWin",
                0,
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                [i as i32 % 40 * 10, 50, 600, 400],
                null_mut(),
            );
            if i == 0 {
                make("BenchChild", 0, WS_CHILD | WS_VISIBLE, [0, 0, 50, 50], h);
            }
        }
        let me = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null());
        let k = windows_sys::Win32::UI::Accessibility::SetWinEventHook(
            EVENT_OBJECT_LOCATIONCHANGE,
            EVENT_OBJECT_LOCATIONCHANGE,
            me,
            Some(stamp),
            GetCurrentProcessId(),
            0,
            WINEVENT_INCONTEXT,
        );
        assert!(!k.is_null());
        make("BenchReady", 0, WS_POPUP, [0, 0, 1, 1], null_mut());
        let mut m: MSG = zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&m);
        }
    }
}
