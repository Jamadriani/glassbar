//! Real windows on a private desktop, so tests never show anything to the user.
use crate::tray::to_wide_null;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::StationsAndDesktops::{CreateDesktopW, SetThreadDesktop};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

/// Each test runs on its own thread, so each gets its own desktop.
pub fn enter_private_desktop(name: &str) {
    const GENERIC_ALL: u32 = 0x1000_0000;
    let name = to_wide_null(&format!("glassbar-test-{name}-{}", std::process::id()));
    unsafe {
        let desk = CreateDesktopW(name.as_ptr(), null(), null(), 0, GENERIC_ALL, null());
        assert!(!desk.is_null());
        assert!(SetThreadDesktop(desk) != 0);
    }
}

pub fn window(ex_style: u32) -> HWND {
    let class = to_wide_null("Static");
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            class.as_ptr(),
            class.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            0,
            0,
            300,
            200,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    };
    assert!(!hwnd.is_null());
    hwnd
}
