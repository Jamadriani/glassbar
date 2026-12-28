use crate::config::{normalize_monitor_key, BorderFlags, ResolvedAppearance, Rgba, TaskbarMode};
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::OnceLock;
use std::time::Instant;
use windows_sys::core::PCSTR;
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, TRUE};
use windows_sys::Win32::Graphics::Dwm::DwmGetColorizationColor;
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, HMONITOR, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, IsWindow, PostMessageW, SendNotifyMessageW,
    WM_DWMCOMPOSITIONCHANGED, WM_SETTINGCHANGE, WM_THEMECHANGED,
};

const WCA_ACCENT_POLICY: u32 = 19;

const ACCENT_DISABLED: u32 = 0;
const ACCENT_ENABLE_GRADIENT: u32 = 1;
const ACCENT_ENABLE_TRANSPARENTGRADIENT: u32 = 2;
const ACCENT_ENABLE_BLURBEHIND: u32 = 3;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;

const ACCENT_FLAG_DRAW_GRADIENT: u32 = 0x02;
const MONITORINFOF_PRIMARY: u32 = 0x01;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AccentPolicy {
    pub accent_state: u32,
    pub accent_flags: u32,
    pub gradient_color: u32,
    pub animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attribute: u32,
    data: *mut c_void,
    size_of_data: usize,
}

type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> BOOL;

static SWCA_FN: OnceLock<Option<SetWindowCompositionAttributeFn>> = OnceLock::new();

fn resolve_swca() -> Option<SetWindowCompositionAttributeFn> {
    *SWCA_FN.get_or_init(|| unsafe {
        let user32 = GetModuleHandleA(c"user32.dll".as_ptr() as PCSTR);
        if user32.is_null() {
            return None;
        }
        let proc = GetProcAddress(user32, c"SetWindowCompositionAttribute".as_ptr() as PCSTR)?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            SetWindowCompositionAttributeFn,
        >(proc))
    })
}

/// Pure policy computation for `SetWindowCompositionAttribute`.
/// Returns `None` for `TaskbarMode::Normal` (native Windows restoration).
pub(crate) fn compute_accent_policy(
    appearance: ResolvedAppearance,
    system_accent_rgb: Rgba,
) -> Option<AccentPolicy> {
    if appearance.mode == TaskbarMode::Normal {
        return None;
    }

    let mut color = appearance.color;
    if appearance.use_system_accent {
        color.r = system_accent_rgb.r;
        color.g = system_accent_rgb.g;
        color.b = system_accent_rgb.b;
    }

    let (accent_state, accent_flags, gradient_color) = match appearance.mode {
        TaskbarMode::Clear => (
            ACCENT_ENABLE_TRANSPARENTGRADIENT,
            ACCENT_FLAG_DRAW_GRADIENT | appearance.borders.0,
            color.to_abgr(),
        ),
        TaskbarMode::Blur => {
            let flags = if color.a > 0 || appearance.borders.0 != 0 {
                ACCENT_FLAG_DRAW_GRADIENT | appearance.borders.0
            } else {
                0
            };
            (ACCENT_ENABLE_BLURBEHIND, flags, color.to_abgr())
        }
        TaskbarMode::Acrylic => {
            // Windows 10 Acrylic requires alpha >= 1 (alpha == 0 glitches/turns solid).
            if color.a == 0 {
                color.a = 1;
            }
            (
                ACCENT_ENABLE_ACRYLICBLURBEHIND,
                ACCENT_FLAG_DRAW_GRADIENT | appearance.borders.0,
                color.to_abgr(),
            )
        }
        TaskbarMode::Opaque => {
            color.a = 255;
            (
                ACCENT_ENABLE_GRADIENT,
                ACCENT_FLAG_DRAW_GRADIENT | appearance.borders.0,
                color.to_abgr(),
            )
        }
        TaskbarMode::Normal => unreachable!(),
    };

    Some(AccentPolicy {
        accent_state,
        accent_flags,
        gradient_color,
        animation_id: 0,
    })
}

/// Apply `SetWindowCompositionAttribute` ONLY to top-level taskbar windows
/// (`Shell_TrayWnd` / `Shell_SecondaryTrayWnd`). Never touches child windows,
/// `WS_EX_LAYERED`, or taskbar geometry so embedded taskbar widgets (like
/// BatteryHub's `WirelessBatteryWidget`) continue working completely untouched.
pub fn apply_accent(hwnd: HWND, appearance: ResolvedAppearance, system_accent_rgb: Rgba) -> bool {
    if hwnd.is_null() {
        return false;
    }
    unsafe {
        if IsWindow(hwnd) == 0 {
            return false;
        }
    }

    let Some(mut policy) = compute_accent_policy(appearance, system_accent_rgb) else {
        restore_taskbar_hwnd(hwnd);
        return true;
    };

    let Some(swca) = resolve_swca() else {
        return false;
    };

    let mut data = WindowCompositionAttribData {
        attribute: WCA_ACCENT_POLICY,
        data: &mut policy as *mut AccentPolicy as *mut c_void,
        size_of_data: size_of::<AccentPolicy>(),
    };

    unsafe { swca(hwnd, &mut data) != 0 }
}

/// Cleanly restore Windows 10's native taskbar styling without restarting `explorer.exe`
/// (preserving all running tray apps and taskbar deskbands/widgets).
pub fn restore_taskbar_hwnd(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        if IsWindow(hwnd) == 0 {
            return;
        }
        if let Some(swca) = resolve_swca() {
            let mut policy = AccentPolicy {
                accent_state: ACCENT_DISABLED,
                accent_flags: 0,
                gradient_color: 0,
                animation_id: 0,
            };
            let mut data = WindowCompositionAttribData {
                attribute: WCA_ACCENT_POLICY,
                data: &mut policy as *mut AccentPolicy as *mut c_void,
                size_of_data: size_of::<AccentPolicy>(),
            };
            let _ = swca(hwnd, &mut data);
        }
        // Prompt Explorer's taskbar window to repaint its native Windows 10 accent.
        let _ = SendNotifyMessageW(hwnd, WM_THEMECHANGED, 0, 0);
        let _ = PostMessageW(hwnd, WM_DWMCOMPOSITIONCHANGED, 0, 0);
        let _ = PostMessageW(hwnd, WM_SETTINGCHANGE, 0, 0);
    }
}

/// Query Windows' current DWM colorization/accent RGB color.
pub fn query_system_accent_rgb() -> Rgba {
    unsafe {
        let mut color: u32 = 0;
        let mut opaque: BOOL = 0;
        if DwmGetColorizationColor(&mut color, &mut opaque) == 0 {
            // DwmGetColorizationColor returns 0xAARRGGBB.
            return Rgba {
                r: ((color >> 16) & 0xFF) as u8,
                g: ((color >> 8) & 0xFF) as u8,
                b: (color & 0xFF) as u8,
                a: 255,
            };
        }
    }
    Rgba {
        r: 0x00,
        g: 0x78,
        b: 0xD7,
        a: 255,
    }
}

/// Cached descriptor for a Windows 10 taskbar window (primary or secondary monitor).
#[derive(Debug, Clone)]
pub struct TaskbarInfo {
    pub hwnd: HWND,
    pub monitor: HMONITOR,
    pub is_primary: bool,
    pub monitor_name_lower: String,
    pub raw_device_name: String,
}

/// Discover all top-level Windows 10 taskbars (`Shell_TrayWnd` and `Shell_SecondaryTrayWnd`).
pub fn discover_taskbars() -> Vec<TaskbarInfo> {
    let mut list: Vec<TaskbarInfo> = Vec::with_capacity(4);

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = &mut *(lparam as *mut Vec<TaskbarInfo>);
        let mut buf = [0u16; 64];
        let len = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if len <= 0 {
            return TRUE;
        }
        let class_slice = &buf[..len as usize];
        let is_primary_cls = utf16_eq_ascii(class_slice, "Shell_TrayWnd");
        let is_secondary_cls =
            !is_primary_cls && utf16_eq_ascii(class_slice, "Shell_SecondaryTrayWnd");

        if is_primary_cls || is_secondary_cls {
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let monitor = if monitor.is_null() {
                MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY)
            } else {
                monitor
            };
            let (raw_device_name, is_primary_mon) = monitor_device_info(monitor);
            let monitor_name_lower = normalize_monitor_key(&raw_device_name);

            list.push(TaskbarInfo {
                hwnd,
                monitor,
                is_primary: is_primary_cls || is_primary_mon,
                monitor_name_lower,
                raw_device_name,
            });
        }
        TRUE
    }

    unsafe {
        EnumWindows(
            Some(enum_proc),
            &mut list as *mut Vec<TaskbarInfo> as LPARAM,
        );
    }

    list
}

pub fn monitor_device_info(monitor: HMONITOR) -> (String, bool) {
    if monitor.is_null() {
        return (String::from("unknown"), false);
    }
    unsafe {
        let mut info: MONITORINFOEXW = std::mem::zeroed();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(monitor, &mut info.monitorInfo) != 0 {
            let nul = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            let name = String::from_utf16_lossy(&info.szDevice[..nul]);
            let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
            return (name, is_primary);
        }
    }
    (String::from("unknown"), false)
}

#[inline]
pub fn utf16_eq_ascii(slice: &[u16], ascii: &str) -> bool {
    if slice.len() != ascii.len() {
        return false;
    }
    slice.iter().zip(ascii.bytes()).all(|(&w, b)| w == b as u16)
}

/// Normalize an appearance with the current system accent color and mode alpha invariants.
#[inline]
pub(crate) fn resolve_effective_appearance(
    mut app: ResolvedAppearance,
    system_accent_rgb: Rgba,
) -> ResolvedAppearance {
    if app.use_system_accent {
        app.color.r = system_accent_rgb.r;
        app.color.g = system_accent_rgb.g;
        app.color.b = system_accent_rgb.b;
        app.use_system_accent = false;
    }
    match app.mode {
        TaskbarMode::Opaque => app.color.a = 255,
        TaskbarMode::Acrylic if app.color.a == 0 => app.color.a = 1,
        _ => {}
    }
    app
}

/// Compute a single interpolated transition frame between two normalized appearances.
pub(crate) fn compute_transition_step(
    from: ResolvedAppearance,
    target: ResolvedAppearance,
    raw_t: f32,
) -> ResolvedAppearance {
    let raw_t = if raw_t.is_finite() {
        raw_t.clamp(0.0, 1.0)
    } else {
        1.0
    };
    if raw_t >= 1.0 {
        return target;
    }

    // Cubic ease-out for crisp, responsive feel.
    let eased_t = 1.0 - (1.0 - raw_t).powi(3);

    // Choose an intermediate composition mode that actually respects interpolated alpha
    // (e.g., Opaque forces alpha=255 in Win32, so Clear<->Opaque must animate as Clear
    // and switch to Opaque only at t=1.0).
    let blend_mode = match (from.mode, target.mode) {
        (TaskbarMode::Clear, TaskbarMode::Opaque) | (TaskbarMode::Opaque, TaskbarMode::Clear) => {
            TaskbarMode::Clear
        }
        (TaskbarMode::Blur | TaskbarMode::Acrylic, TaskbarMode::Clear | TaskbarMode::Opaque) => {
            from.mode
        }
        _ => target.mode,
    };

    // Preserve visible RGB when fading from/to 0-alpha transparent so colors never
    // muddy through black mid-fade.
    let mut start_color = from.color;
    let mut end_color = target.color;
    if start_color.a == 0 && end_color.a > 0 {
        start_color.r = end_color.r;
        start_color.g = end_color.g;
        start_color.b = end_color.b;
    } else if end_color.a == 0 && start_color.a > 0 {
        end_color.r = start_color.r;
        end_color.g = start_color.g;
        end_color.b = start_color.b;
    }

    let blended_color = start_color.lerp(end_color, eased_t);

    ResolvedAppearance {
        mode: blend_mode,
        color: blended_color,
        borders: if eased_t >= 0.5 {
            target.borders
        } else {
            from.borders
        },
        use_system_accent: false,
    }
}

/// Per-taskbar smooth color/opacity transition state.
#[derive(Debug, Clone)]
struct TransitionSlot {
    current: ResolvedAppearance,
    from: ResolvedAppearance,
    target: ResolvedAppearance,
    started_at: Instant,
    /// Head start given to the transition by its immediately drawn first frame.
    lead_ms: u32,
    duration_ms: u32,
    animating: bool,
}

impl TransitionSlot {
    /// Move `current` to where the transition should be at `now`.
    fn step(&mut self, now: Instant) {
        let elapsed_ms =
            now.duration_since(self.started_at).as_secs_f32() * 1000.0 + self.lead_ms as f32;
        let raw_t = if self.duration_ms == 0 {
            1.0
        } else {
            (elapsed_ms / self.duration_ms as f32).clamp(0.0, 1.0)
        };
        self.current = compute_transition_step(self.from, self.target, raw_t);
        self.animating = raw_t < 1.0;
    }
}

/// Manages current + smoothly transitioning appearance per taskbar HWND.
pub struct TaskbarAnimator {
    slots: HashMap<isize, TransitionSlot>,
}

impl TaskbarAnimator {
    pub fn new() -> Self {
        Self {
            slots: HashMap::with_capacity(4),
        }
    }

    pub fn clear(&mut self) {
        self.slots.clear();
    }

    /// Set desired target appearance for `hwnd`. Returns `true` if any transition is active.
    pub fn set_target(
        &mut self,
        hwnd: HWND,
        target: ResolvedAppearance,
        enable_transitions: bool,
        duration_ms: u32,
        frame_ms: u32,
        system_accent_rgb: Rgba,
    ) -> bool {
        if hwnd.is_null() {
            return self.has_active_animations();
        }
        let key = hwnd as isize;
        let now = Instant::now();
        let effective_target = resolve_effective_appearance(target, system_accent_rgb);

        match self.slots.get_mut(&key) {
            None => {
                apply_accent(hwnd, effective_target, system_accent_rgb);
                self.slots.insert(
                    key,
                    TransitionSlot {
                        current: effective_target,
                        from: effective_target,
                        target: effective_target,
                        started_at: now,
                        lead_ms: 0,
                        duration_ms: 0,
                        animating: false,
                    },
                );
            }
            Some(slot) => {
                if slot.target == effective_target {
                    if slot.animating {
                        // If transitions were disabled mid-flight, snap cleanly to target now.
                        if !enable_transitions || duration_ms == 0 {
                            slot.current = effective_target;
                            slot.from = effective_target;
                            slot.animating = false;
                            apply_accent(hwnd, effective_target, system_accent_rgb);
                        }
                    } else if slot.current.mode != TaskbarMode::Normal {
                        // Re-assert current appearance (guards against Explorer silent resets),
                        // but NEVER spam WM_THEMECHANGED when already in Normal mode!
                        apply_accent(hwnd, slot.current, system_accent_rgb);
                    }
                    return self.has_active_animations();
                }

                // Animate smoothly if enabled and neither endpoint is `Normal`.
                let can_animate = enable_transitions
                    && duration_ms > 0
                    && slot.current.mode != TaskbarMode::Normal
                    && effective_target.mode != TaskbarMode::Normal;

                if can_animate {
                    // The frame already on screen counts as frame zero, so draw the first
                    // changed frame now instead of waiting a whole timer tick for it.
                    slot.from = slot.current;
                    slot.target = effective_target;
                    slot.started_at = now;
                    slot.lead_ms = frame_ms;
                    slot.duration_ms = duration_ms;
                    slot.step(now);
                    apply_accent(hwnd, slot.current, system_accent_rgb);
                } else {
                    slot.current = effective_target;
                    slot.from = effective_target;
                    slot.target = effective_target;
                    slot.animating = false;
                    apply_accent(hwnd, effective_target, system_accent_rgb);
                }
            }
        }

        self.has_active_animations()
    }

    /// Immediately complete all in-progress transitions (e.g., when user disables transitions).
    pub fn finish_all(&mut self, system_accent_rgb: Rgba) {
        let mut dead_keys = Vec::new();
        for (&key, slot) in &mut self.slots {
            if !slot.animating {
                continue;
            }
            let hwnd = key as HWND;
            if unsafe { IsWindow(hwnd) == 0 } {
                dead_keys.push(key);
                continue;
            }
            slot.current = slot.target;
            slot.from = slot.target;
            slot.animating = false;
            apply_accent(hwnd, slot.current, system_accent_rgb);
        }
        for key in dead_keys {
            self.slots.remove(&key);
        }
    }

    /// Advance active animations by one frame. Returns `true` if animations are still running.
    pub fn tick(&mut self, system_accent_rgb: Rgba) -> bool {
        let now = Instant::now();
        let mut any_active = false;
        let mut dead_keys = Vec::new();

        for (&key, slot) in &mut self.slots {
            if !slot.animating {
                continue;
            }
            let hwnd = key as HWND;
            if unsafe { IsWindow(hwnd) == 0 } {
                dead_keys.push(key);
                continue;
            }
            slot.step(now);
            any_active |= slot.animating;
            apply_accent(hwnd, slot.current, system_accent_rgb);
        }

        for key in dead_keys {
            self.slots.remove(&key);
        }

        any_active
    }

    /// Zero-allocation keepalive pass: re-assert the cached appearance for each taskbar HWND.
    /// Returns `false` if any taskbar HWND is no longer valid (caller should rediscover taskbars).
    pub fn reassert_all(&mut self, taskbars: &[TaskbarInfo], system_accent_rgb: Rgba) -> bool {
        let mut all_valid = true;
        for tb in taskbars {
            if unsafe { IsWindow(tb.hwnd) == 0 } {
                self.slots.remove(&(tb.hwnd as isize));
                all_valid = false;
                continue;
            }
            let key = tb.hwnd as isize;
            if let Some(slot) = self.slots.get(&key) {
                if !slot.animating && slot.current.mode != TaskbarMode::Normal {
                    apply_accent(tb.hwnd, slot.current, system_accent_rgb);
                }
            }
        }
        all_valid
    }

    pub fn has_active_animations(&self) -> bool {
        self.slots.values().any(|s| s.animating)
    }
}

pub fn preset_appearance(mode: TaskbarMode) -> ResolvedAppearance {
    match mode {
        TaskbarMode::Clear => ResolvedAppearance {
            mode: TaskbarMode::Clear,
            color: Rgba::TRANSPARENT,
            borders: BorderFlags::NONE,
            use_system_accent: false,
        },
        TaskbarMode::Blur => ResolvedAppearance {
            mode: TaskbarMode::Blur,
            color: Rgba {
                r: 0x10,
                g: 0x10,
                b: 0x16,
                a: 0x60,
            },
            borders: BorderFlags::NONE,
            use_system_accent: false,
        },
        TaskbarMode::Acrylic => ResolvedAppearance {
            mode: TaskbarMode::Acrylic,
            color: Rgba {
                r: 0x14,
                g: 0x14,
                b: 0x1C,
                a: 0xB8,
            },
            borders: BorderFlags::NONE,
            use_system_accent: false,
        },
        TaskbarMode::Opaque => ResolvedAppearance {
            mode: TaskbarMode::Opaque,
            color: Rgba {
                r: 0x14,
                g: 0x14,
                b: 0x18,
                a: 0xFF,
            },
            borders: BorderFlags::NONE,
            use_system_accent: false,
        },
        TaskbarMode::Normal => ResolvedAppearance {
            mode: TaskbarMode::Normal,
            color: Rgba::TRANSPARENT,
            borders: BorderFlags::NONE,
            use_system_accent: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCENT: Rgba = Rgba {
        r: 0x11,
        g: 0x66,
        b: 0xCC,
        a: 0xFF,
    };

    #[test]
    fn policy_normal_returns_none() {
        let app = preset_appearance(TaskbarMode::Normal);
        assert!(compute_accent_policy(app, ACCENT).is_none());
    }

    #[test]
    fn policy_acrylic_clamps_zero_alpha_to_one() {
        let app = ResolvedAppearance {
            mode: TaskbarMode::Acrylic,
            color: Rgba {
                r: 0x10,
                g: 0x20,
                b: 0x30,
                a: 0,
            },
            borders: BorderFlags(BorderFlags::TOP),
            use_system_accent: false,
        };
        let p = compute_accent_policy(app, ACCENT).unwrap();
        assert_eq!(p.accent_state, ACCENT_ENABLE_ACRYLICBLURBEHIND);
        assert_eq!(p.accent_flags, ACCENT_FLAG_DRAW_GRADIENT | BorderFlags::TOP);
        assert_eq!((p.gradient_color >> 24) & 0xFF, 1);
    }

    #[test]
    fn policy_opaque_forces_full_alpha() {
        let app = ResolvedAppearance {
            mode: TaskbarMode::Opaque,
            color: Rgba {
                r: 0xAA,
                g: 0xBB,
                b: 0xCC,
                a: 0x40,
            },
            borders: BorderFlags::NONE,
            use_system_accent: false,
        };
        let p = compute_accent_policy(app, ACCENT).unwrap();
        assert_eq!(p.accent_state, ACCENT_ENABLE_GRADIENT);
        assert_eq!(p.gradient_color, 0xFFCC_BBAA);
    }

    #[test]
    fn policy_system_accent_overrides_rgb_keeps_alpha() {
        let app = ResolvedAppearance {
            mode: TaskbarMode::Blur,
            color: Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 0x80,
            },
            borders: BorderFlags::NONE,
            use_system_accent: true,
        };
        let p = compute_accent_policy(app, ACCENT).unwrap();
        assert_eq!(p.accent_state, ACCENT_ENABLE_BLURBEHIND);
        assert_eq!(
            p.gradient_color,
            Rgba {
                r: 0x11,
                g: 0x66,
                b: 0xCC,
                a: 0x80
            }
            .to_abgr()
        );
    }

    #[test]
    fn transition_clear_to_opaque_fades_alpha_via_clear_mode() {
        let from = resolve_effective_appearance(preset_appearance(TaskbarMode::Clear), ACCENT);
        let to = resolve_effective_appearance(
            ResolvedAppearance {
                mode: TaskbarMode::Opaque,
                color: Rgba {
                    r: 0xFF,
                    g: 0x80,
                    b: 0x20,
                    a: 0xFF,
                },
                borders: BorderFlags(BorderFlags::TOP),
                use_system_accent: false,
            },
            ACCENT,
        );

        let mid = compute_transition_step(from, to, 0.5);
        // Must animate as Clear (ACCENT_ENABLE_TRANSPARENTGRADIENT) so alpha actually fades!
        assert_eq!(mid.mode, TaskbarMode::Clear);
        // RGB should stay pure target color instead of muddying from black.
        assert_eq!(mid.color.r, 0xFF);
        assert_eq!(mid.color.g, 0x80);
        assert_eq!(mid.color.b, 0x20);
        // Ease-out at t=0.5 => 1 - 0.5^3 = 0.875 => round(223.125) = 223.
        assert_eq!(mid.color.a, 223);
        assert_eq!(mid.borders.0, BorderFlags::TOP);

        let end = compute_transition_step(from, to, 1.0);
        assert_eq!(end, to);
    }

    #[test]
    fn transition_acrylic_to_clear_preserves_rgb_and_mode_until_end() {
        let from = resolve_effective_appearance(
            ResolvedAppearance {
                mode: TaskbarMode::Acrylic,
                color: Rgba {
                    r: 0x30,
                    g: 0x40,
                    b: 0x50,
                    a: 200,
                },
                borders: BorderFlags::NONE,
                use_system_accent: false,
            },
            ACCENT,
        );
        let to = resolve_effective_appearance(preset_appearance(TaskbarMode::Clear), ACCENT);

        let mid = compute_transition_step(from, to, 0.5);
        assert_eq!(mid.mode, TaskbarMode::Acrylic);
        assert_eq!(mid.color.r, 0x30);
        assert_eq!(mid.color.g, 0x40);
        assert_eq!(mid.color.b, 0x50);
        assert!(mid.color.a > 0 && mid.color.a < 200);

        let end = compute_transition_step(from, to, 1.0);
        assert_eq!(end, to);
    }

    #[test]
    fn first_frame_is_visible_immediately_and_still_ends_on_target() {
        let from = resolve_effective_appearance(preset_appearance(TaskbarMode::Clear), ACCENT);
        let target = resolve_effective_appearance(preset_appearance(TaskbarMode::Acrylic), ACCENT);
        let now = Instant::now();
        let mut slot = TransitionSlot {
            current: from,
            from,
            target,
            started_at: now,
            lead_ms: 15,
            duration_ms: 75,
            animating: false,
        };
        slot.step(now);
        assert!(slot.animating);
        assert_ne!(slot.current, from);
        assert_ne!(slot.current, target);
        slot.step(now + std::time::Duration::from_millis(60));
        assert!(!slot.animating);
        assert_eq!(slot.current, target);
    }

    #[test]
    fn utf16_eq_ascii_works() {
        let wide: Vec<u16> = "Shell_TrayWnd".encode_utf16().collect();
        assert!(utf16_eq_ascii(&wide, "Shell_TrayWnd"));
        assert!(!utf16_eq_ascii(&wide, "Shell_SecondaryTrayWnd"));
        assert!(!utf16_eq_ascii(&wide, "shell_traywnd"));
    }
}
