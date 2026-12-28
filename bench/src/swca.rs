//! Cost of the styling call on our own off-screen window on the real desktop.
use std::ptr::{null, null_mut};
use std::time::Instant;
use windows_sys::Win32::System::LibraryLoader::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
#[repr(C)]
struct D {
    a: u32,
    p: *mut [u32; 4],
    n: usize,
}
type F = unsafe extern "system" fn(*mut core::ffi::c_void, *mut D) -> i32;
pub fn run() {
    unsafe {
        let u = GetModuleHandleA(c"user32.dll".as_ptr() as _);
        let set: F = std::mem::transmute(
            GetProcAddress(u, c"SetWindowCompositionAttribute".as_ptr() as _).unwrap(),
        );
        let get: F = std::mem::transmute(
            GetProcAddress(u, c"GetWindowCompositionAttribute".as_ptr() as _).unwrap(),
        );
        let cls = crate::desk::w("Static");
        let h = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            cls.as_ptr(),
            null(),
            WS_POPUP | WS_VISIBLE,
            -3000,
            -3000,
            1920,
            40,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        let mut p = [4u32, 2, 0xC7181212, 0];
        let mut d = D {
            a: 19,
            p: &mut p,
            n: 16,
        };
        println!("set -> {}", set(h, &mut d));
        let mut q = [9u32; 4];
        let mut g = D {
            a: 19,
            p: &mut q,
            n: 16,
        };
        println!(
            "get -> {} {:X?} err {}",
            get(h, &mut g),
            q,
            windows_sys::Win32::Foundation::GetLastError()
        );
        let mut t = |l: &str, gap: u64, f: &mut dyn FnMut()| {
            let (mut ns, mut cy) = (vec![], vec![]);
            for _ in 0..60 {
                std::thread::sleep(std::time::Duration::from_millis(gap));
                let (mut a, mut b) = (0, 0);
                QueryThreadCycleTime(GetCurrentThread(), &mut a);
                let i = Instant::now();
                f();
                ns.push(i.elapsed().as_nanos());
                QueryThreadCycleTime(GetCurrentThread(), &mut b);
                cy.push(b - a);
            }
            ns.sort();
            cy.sort();
            println!(
                "{l:<28} gap {gap:>3}ms  {:>8} ns  {:>8} cycles",
                ns[30], cy[30]
            );
        };
        for gap in [0, 50] {
            t("(nothing)", gap, &mut || {});
            t("set same policy", gap, &mut || {
                set(h, &mut d);
            });
            t("get policy", gap, &mut || {
                get(h, &mut g);
            });
            t("IsWindow", gap, &mut || {
                IsWindow(h);
            });
        }
        DestroyWindow(h);
    }
}
