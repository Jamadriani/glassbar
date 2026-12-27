use crate::config::TaskbarMode;
use std::ffi::OsStr;
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, GetDC, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    PostMessageW, SetForegroundWindow, TrackPopupMenuEx, HICON, ICONINFO, MF_CHECKED, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WM_APP,
    WM_NULL,
};

pub const WM_TRAY_ICON: u32 = WM_APP + 10;
const TRAY_UID: u32 = 0x4742_0001;

pub const CMD_MODE_DYNAMIC: u16 = 1001;
pub const CMD_MODE_CLEAR: u16 = 1002;
pub const CMD_MODE_BLUR: u16 = 1003;
pub const CMD_MODE_ACRYLIC: u16 = 1004;
pub const CMD_MODE_OPAQUE: u16 = 1005;
pub const CMD_MODE_NORMAL: u16 = 1006;

pub const CMD_TOGGLE_MAXIMIZED: u16 = 1010;
pub const CMD_TOGGLE_TRANSITIONS: u16 = 1011;
pub const CMD_OPEN_CONFIG: u16 = 1020;
pub const CMD_RELOAD_CONFIG: u16 = 1021;
pub const CMD_TOGGLE_AUTOSTART: u16 = 1022;
pub const CMD_EXIT: u16 = 1099;

const RUN_REG_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE_NAME: &str = "GlassBar";

pub struct TrayIcon {
    hwnd: HWND,
    hicon: HICON,
    installed: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND) -> Self {
        let hicon = create_glassbar_icon();
        Self {
            hwnd,
            hicon,
            installed: false,
        }
    }

    pub fn install(&mut self, tooltip: &str) {
        if self.hwnd.is_null() {
            return;
        }
        let nid = self.build_nid(tooltip);
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) != 0 };
        self.installed = ok;
    }

    pub fn update_tooltip(&self, tooltip: &str) {
        if !self.installed {
            return;
        }
        let nid = self.build_nid(tooltip);
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn remove(&mut self) {
        if !self.installed {
            return;
        }
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_UID;
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        self.installed = false;
    }

    fn build_nid(&self, tooltip: &str) -> NOTIFYICONDATAW {
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_UID;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_ICON;
        nid.hIcon = self.hicon;

        let wide: Vec<u16> = OsStr::new(tooltip).encode_wide().collect();
        let mut copy_len = wide.len().min(nid.szTip.len() - 1);
        // Never slice right between a UTF-16 surrogate pair.
        if copy_len > 0 && (0xD800..=0xDBFF).contains(&wide[copy_len - 1]) {
            copy_len -= 1;
        }
        nid.szTip[..copy_len].copy_from_slice(&wide[..copy_len]);
        nid
    }

    pub fn show_context_menu(
        hwnd: HWND,
        override_mode: Option<TaskbarMode>,
        maximized_enabled: bool,
        transitions_enabled: bool,
        autostart_enabled: bool,
    ) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }

            let header = match override_mode {
                None => "GlassBar  [Dynamic]".to_string(),
                Some(m) => format!("GlassBar  [Override: {}]", m.as_str()),
            };
            append_item(menu, 0, &header, MF_STRING | MF_GRAYED);
            AppendMenuW(menu, MF_SEPARATOR, 0, null());

            append_radio(
                menu,
                CMD_MODE_DYNAMIC,
                "Dynamic (Config)",
                override_mode.is_none(),
            );
            append_radio(
                menu,
                CMD_MODE_CLEAR,
                "Clear (Transparent)",
                override_mode == Some(TaskbarMode::Clear),
            );
            append_radio(
                menu,
                CMD_MODE_BLUR,
                "Blur",
                override_mode == Some(TaskbarMode::Blur),
            );
            append_radio(
                menu,
                CMD_MODE_ACRYLIC,
                "Acrylic",
                override_mode == Some(TaskbarMode::Acrylic),
            );
            append_radio(
                menu,
                CMD_MODE_OPAQUE,
                "Opaque",
                override_mode == Some(TaskbarMode::Opaque),
            );
            append_radio(
                menu,
                CMD_MODE_NORMAL,
                "Pause (Native Windows)",
                override_mode == Some(TaskbarMode::Normal),
            );

            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            append_check(
                menu,
                CMD_TOGGLE_MAXIMIZED,
                "React to Maximized Windows",
                maximized_enabled,
            );
            append_check(
                menu,
                CMD_TOGGLE_TRANSITIONS,
                "Smooth Transitions",
                transitions_enabled,
            );

            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            append_item(
                menu,
                CMD_OPEN_CONFIG,
                "Edit Config (glassbar.toml)",
                MF_STRING,
            );
            append_item(menu, CMD_RELOAD_CONFIG, "Reload Config", MF_STRING);
            append_check(
                menu,
                CMD_TOGGLE_AUTOSTART,
                "Start with Windows",
                autostart_enabled,
            );

            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            append_item(menu, CMD_EXIT, "Restore Taskbar && Exit", MF_STRING);

            let mut pt: POINT = std::mem::zeroed();
            GetCursorPos(&mut pt);
            SetForegroundWindow(hwnd);
            TrackPopupMenuEx(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                hwnd,
                null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.remove();
        if !self.hicon.is_null() {
            unsafe {
                DestroyIcon(self.hicon);
            }
        }
    }
}

unsafe fn append_item(menu: *mut core::ffi::c_void, id: u16, label: &str, flags: u32) {
    let w = to_wide_null(label);
    AppendMenuW(menu, flags, id as usize, w.as_ptr());
}

unsafe fn append_check(menu: *mut core::ffi::c_void, id: u16, label: &str, checked: bool) {
    let flags = MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED };
    append_item(menu, id, label, flags);
}

unsafe fn append_radio(menu: *mut core::ffi::c_void, id: u16, label: &str, selected: bool) {
    append_check(menu, id, label, selected);
}

pub fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

// Avoid shell associations and executable lookups in the current directory.
fn system_editor() -> Option<std::path::PathBuf> {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 512];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return None;
    }
    let dir = std::ffi::OsString::from_wide(&buf[..len]);
    Some(std::path::PathBuf::from(dir).join("notepad.exe"))
}

pub fn open_file_in_editor(path: &Path) {
    if let Some(editor) = system_editor() {
        let _ = std::process::Command::new(editor).arg(path).spawn();
    }
}

pub fn is_autostart_enabled() -> bool {
    unsafe {
        let subkey = to_wide_null(RUN_REG_SUBKEY);
        let value = to_wide_null(RUN_VALUE_NAME);
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return false;
        }
        let exists = RegQueryValueExW(
            hkey,
            value.as_ptr(),
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
        ) == 0;
        RegCloseKey(hkey);
        exists
    }
}

pub fn set_autostart(enable: bool, custom_config: Option<&Path>) -> bool {
    unsafe {
        let subkey = to_wide_null(RUN_REG_SUBKEY);
        let value = to_wide_null(RUN_VALUE_NAME);
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey) != 0 {
            return false;
        }
        let ok = if enable {
            let exe = match std::env::current_exe() {
                Ok(p) => p,
                Err(_) => {
                    RegCloseKey(hkey);
                    return false;
                }
            };
            let exe_s = exe.to_string_lossy();
            if exe_s.contains('"') || exe_s.contains('\0') {
                RegCloseKey(hkey);
                return false;
            }
            let cmd = match custom_config {
                Some(cfg) => {
                    let cfg_s = cfg.to_string_lossy();
                    if cfg_s.contains('"') || cfg_s.contains('\0') {
                        RegCloseKey(hkey);
                        return false;
                    }
                    format!("\"{exe_s}\" --config \"{cfg_s}\"")
                }
                None => format!("\"{exe_s}\""),
            };
            let wide = to_wide_null(&cmd);
            RegSetValueExW(
                hkey,
                value.as_ptr(),
                0,
                REG_SZ,
                wide.as_ptr() as *const u8,
                (wide.len() * 2) as u32,
            ) == 0
        } else {
            let res = RegDeleteValueW(hkey, value.as_ptr());
            res == 0 || res == ERROR_FILE_NOT_FOUND
        };
        RegCloseKey(hkey);
        ok
    }
}

/// Programmatically create a crisp 32x32 ARGB tray icon depicting a translucent glass bar.
fn create_glassbar_icon() -> HICON {
    const W: i32 = 32;
    const H: i32 = 32;

    unsafe {
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = W;
        bmi.bmiHeader.biHeight = -H; // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;

        let hdc = GetDC(null_mut());
        let mut bits: *mut core::ffi::c_void = null_mut();
        let hbm_color = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if !hdc.is_null() {
            ReleaseDC(null_mut(), hdc);
        }

        if hbm_color.is_null() || bits.is_null() {
            if !hbm_color.is_null() {
                DeleteObject(hbm_color as _);
            }
            return null_mut();
        }

        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (W * H) as usize);
        for y in 0..H {
            for x in 0..W {
                let idx = (y * W + x) as usize;
                let mut px: u32 = 0x0000_0000;

                // Outer glass monitor frame (rounded rectangle).
                let in_frame = (2..=29).contains(&x) && (4..=27).contains(&y);
                let is_corner = (x == 2 || x == 29) && (y == 4 || y == 27);
                if in_frame && !is_corner {
                    let is_border = x == 2 || x == 29 || y == 4 || y == 27;
                    if is_border {
                        // Soft cyan/white glass rim.
                        px = argb(235, 165, 225, 255);
                    } else if (20..=26).contains(&y) {
                        // Frosted glass taskbar strip at bottom.
                        let t = (x as f32) / 31.0;
                        let r = (70.0 + t * 55.0) as u8;
                        let g = (175.0 + t * 45.0) as u8;
                        let b = 255u8;
                        px = argb(220, r, g, b);
                        // Tiny taskbar icon dots on the left & clock pill on the right.
                        if (22..=24).contains(&y)
                            && (x == 6 || x == 7 || x == 10 || x == 11 || x == 14 || x == 15)
                        {
                            px = argb(255, 255, 255, 255);
                        }
                        if y == 23 && (23..=26).contains(&x) {
                            px = argb(245, 255, 255, 255);
                        }
                    } else {
                        // Translucent upper desktop glass pane with subtle diagonal sheen.
                        let sheen = if (x - y).abs() <= 2 { 55 } else { 0 };
                        px = argb(75 + sheen, 130 + sheen, 200 + (sheen / 2), 255);
                    }
                }

                pixels[idx] = px;
            }
        }

        let mask_bits = [0u8; (W * H / 8) as usize];
        let hbm_mask = CreateBitmap(W, H, 1, 1, mask_bits.as_ptr() as *const _);
        if hbm_mask.is_null() {
            DeleteObject(hbm_color as _);
            return null_mut();
        }

        let mut icon_info: ICONINFO = std::mem::zeroed();
        icon_info.fIcon = 1;
        icon_info.hbmColor = hbm_color;
        icon_info.hbmMask = hbm_mask;

        let hicon = CreateIconIndirect(&icon_info);
        DeleteObject(hbm_color as _);
        DeleteObject(hbm_mask as _);
        hicon
    }
}

#[inline]
fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    // Premultiplied BGRA in memory (little-endian u32 = 0xAARRGGBB).
    let af = a as f32 / 255.0;
    let pr = (r as f32 * af).round() as u32;
    let pg = (g as f32 * af).round() as u32;
    let pb = (b as f32 * af).round() as u32;
    ((a as u32) << 24) | (pr << 16) | (pg << 8) | pb
}

#[cfg(test)]
mod tests {
    #[test]
    fn editor_has_absolute_system_path() {
        let path = super::system_editor().expect("Windows system directory");
        assert!(path.is_absolute());
        assert!(path.ends_with("notepad.exe"));
    }
}
