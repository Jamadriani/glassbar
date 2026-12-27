use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Visual mode applied via `SetWindowCompositionAttribute` (`WCA_ACCENT_POLICY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum TaskbarMode {
    /// Fully transparent (or tinted transparent when alpha > 0).
    #[default]
    Clear,
    /// Classic Windows 10 blur behind.
    Blur,
    /// Windows 10 Fluent Acrylic blur with tint.
    Acrylic,
    /// Solid opaque color.
    Opaque,
    /// Do not override; let Windows draw its native taskbar.
    Normal,
}

impl TaskbarMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clear => "clear",
            Self::Blur => "blur",
            Self::Acrylic => "acrylic",
            Self::Opaque => "opaque",
            Self::Normal => "normal",
        }
    }

    pub fn from_cli(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "clear" | "transparent" => Some(Self::Clear),
            "blur" => Some(Self::Blur),
            "acrylic" => Some(Self::Acrylic),
            "opaque" | "solid" => Some(Self::Opaque),
            "normal" | "native" | "disabled" => Some(Self::Normal),
            _ => None,
        }
    }
}

/// RGBA color (0..=255 per channel).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const TRANSPARENT: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };

    /// Win32 `ACCENT_POLICY.gradient_color` uses ABGR (`0xAABBGGRR`).
    #[inline]
    pub fn to_abgr(self) -> u32 {
        ((self.a as u32) << 24) | ((self.b as u32) << 16) | ((self.g as u32) << 8) | (self.r as u32)
    }

    /// Linearly interpolate between two colors with `t` in `0.0..=1.0`.
    #[inline]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let mix = |a: u8, b: u8| -> u8 {
            ((a as f32) + ((b as f32) - (a as f32)) * t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Self {
            r: mix(self.r, other.r),
            g: mix(self.g, other.g),
            b: mix(self.b, other.b),
            a: mix(self.a, other.a),
        }
    }

    /// Parse `#RGB`, `#RGBA`, `#RRGGBB`, or `#RRGGBBAA` (with or without leading `#`).
    pub fn parse_hex(input: &str) -> Result<Self, String> {
        let hex = input.trim().trim_start_matches('#');
        if !hex.is_ascii() {
            return Err(format!(
                "invalid hex color '{input}' (non-ASCII characters)"
            ));
        }
        match hex.len() {
            3 => {
                let r = parse_nibble(&hex[0..1])? * 17;
                let g = parse_nibble(&hex[1..2])? * 17;
                let b = parse_nibble(&hex[2..3])? * 17;
                Ok(Self { r, g, b, a: 255 })
            }
            4 => {
                let r = parse_nibble(&hex[0..1])? * 17;
                let g = parse_nibble(&hex[1..2])? * 17;
                let b = parse_nibble(&hex[2..3])? * 17;
                let a = parse_nibble(&hex[3..4])? * 17;
                Ok(Self { r, g, b, a })
            }
            6 => {
                let r = parse_byte(&hex[0..2])?;
                let g = parse_byte(&hex[2..4])?;
                let b = parse_byte(&hex[4..6])?;
                Ok(Self { r, g, b, a: 255 })
            }
            8 => {
                let r = parse_byte(&hex[0..2])?;
                let g = parse_byte(&hex[2..4])?;
                let b = parse_byte(&hex[4..6])?;
                let a = parse_byte(&hex[6..8])?;
                Ok(Self { r, g, b, a })
            }
            _ => Err(format!(
                "invalid hex color '{input}' (expected #RGB, #RGBA, #RRGGBB, or #RRGGBBAA)"
            )),
        }
    }
}

fn parse_nibble(s: &str) -> Result<u8, String> {
    u8::from_str_radix(s, 16).map_err(|_| format!("invalid hex digit '{s}'"))
}

fn parse_byte(s: &str) -> Result<u8, String> {
    u8::from_str_radix(s, 16).map_err(|_| format!("invalid hex byte '{s}'"))
}

/// Optional taskbar edge border flags (`ACCENT_POLICY.accent_flags`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BorderFlags(pub u32);

impl BorderFlags {
    pub const NONE: Self = Self(0);
    pub const LEFT: u32 = 0x20;
    pub const TOP: u32 = 0x40;
    pub const RIGHT: u32 = 0x80;
    pub const BOTTOM: u32 = 0x100;
    pub const ALL: u32 = Self::LEFT | Self::TOP | Self::RIGHT | Self::BOTTOM;

    pub fn from_spec(spec: &BorderSpec) -> Result<Self, String> {
        match spec {
            BorderSpec::Single(s) => Ok(Self(parse_border_token(s)?)),
            BorderSpec::List(items) => {
                let mut mask = 0u32;
                for item in items {
                    mask |= parse_border_token(item)?;
                }
                Ok(Self(mask))
            }
        }
    }
}

fn parse_border_token(s: &str) -> Result<u32, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "" | "none" => Ok(0),
        "left" => Ok(BorderFlags::LEFT),
        "top" => Ok(BorderFlags::TOP),
        "right" => Ok(BorderFlags::RIGHT),
        "bottom" => Ok(BorderFlags::BOTTOM),
        "all" => Ok(BorderFlags::ALL),
        other => Err(format!(
            "invalid border '{other}' (expected none, top, bottom, left, right, or all)"
        )),
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum BorderSpec {
    Single(String),
    List(Vec<String>),
}

impl Default for BorderSpec {
    fn default() -> Self {
        Self::Single("none".to_string())
    }
}

/// Supports either float `0.0..=1.0` or integer `0..=255` in TOML.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(untagged)]
pub enum OpacityValue {
    Int(u16),
    Float(f32),
}

impl OpacityValue {
    pub fn to_alpha(self) -> Result<u8, String> {
        match self {
            Self::Int(v) => {
                if v > 255 {
                    Err(format!(
                        "invalid opacity {v} (integer opacity must be 0..=255)"
                    ))
                } else {
                    Ok(v as u8)
                }
            }
            Self::Float(f) => {
                if !f.is_finite() || f < 0.0 || f > 255.0 {
                    return Err(format!(
                        "invalid opacity {f} (expected 0.0..=1.0 or 0..=255)"
                    ));
                }
                if f <= 1.0 {
                    Ok((f * 255.0).round().clamp(0.0, 255.0) as u8)
                } else {
                    Ok(f.round().clamp(0.0, 255.0) as u8)
                }
            }
        }
    }
}

/// Resolved appearance ready to pass to the Win32 accent engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedAppearance {
    pub mode: TaskbarMode,
    pub color: Rgba,
    pub borders: BorderFlags,
    pub use_system_accent: bool,
}

impl Default for ResolvedAppearance {
    fn default() -> Self {
        Self {
            mode: TaskbarMode::Clear,
            color: Rgba::TRANSPARENT,
            borders: BorderFlags::NONE,
            use_system_accent: false,
        }
    }
}

/// Raw appearance block from TOML.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub mode: TaskbarMode,
    pub color: String,
    pub opacity: Option<OpacityValue>,
    pub borders: BorderSpec,
    pub use_system_accent: bool,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            mode: TaskbarMode::Clear,
            color: "#00000000".to_string(),
            opacity: None,
            borders: BorderSpec::default(),
            use_system_accent: false,
        }
    }
}

impl AppearanceConfig {
    pub fn resolve(&self) -> Result<ResolvedAppearance, String> {
        let mut color = Rgba::parse_hex(&self.color)?;
        if let Some(opacity) = self.opacity {
            color.a = opacity.to_alpha()?;
        }
        Ok(ResolvedAppearance {
            mode: self.mode,
            color,
            borders: BorderFlags::from_spec(&self.borders)?,
            use_system_accent: self.use_system_accent,
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct StateConfig {
    pub enabled: bool,
    #[serde(flatten)]
    pub appearance: AppearanceConfig,
}

impl Default for StateConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            appearance: AppearanceConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct StatesConfig {
    pub default: AppearanceConfig,
    pub maximized: StateConfig,
    pub fullscreen: StateConfig,
    pub start_opened: StateConfig,
    pub search_opened: StateConfig,
    pub task_view_opened: StateConfig,
    pub battery_saver: StateConfig,
}

impl Default for StatesConfig {
    fn default() -> Self {
        Self {
            default: AppearanceConfig {
                mode: TaskbarMode::Clear,
                color: "#00000000".to_string(),
                opacity: None,
                borders: BorderSpec::Single("none".to_string()),
                use_system_accent: false,
            },
            maximized: StateConfig {
                enabled: true,
                appearance: AppearanceConfig {
                    mode: TaskbarMode::Acrylic,
                    color: "#121218".to_string(),
                    opacity: Some(OpacityValue::Float(0.78)),
                    borders: BorderSpec::Single("none".to_string()),
                    use_system_accent: false,
                },
            },
            fullscreen: StateConfig {
                enabled: false,
                appearance: AppearanceConfig {
                    mode: TaskbarMode::Normal,
                    color: "#00000000".to_string(),
                    opacity: None,
                    borders: BorderSpec::Single("none".to_string()),
                    use_system_accent: false,
                },
            },
            start_opened: StateConfig {
                enabled: true,
                appearance: AppearanceConfig {
                    mode: TaskbarMode::Acrylic,
                    color: "#16161E".to_string(),
                    opacity: Some(OpacityValue::Float(0.84)),
                    borders: BorderSpec::Single("none".to_string()),
                    use_system_accent: false,
                },
            },
            search_opened: StateConfig {
                enabled: true,
                appearance: AppearanceConfig {
                    mode: TaskbarMode::Acrylic,
                    color: "#16161E".to_string(),
                    opacity: Some(OpacityValue::Float(0.84)),
                    borders: BorderSpec::Single("none".to_string()),
                    use_system_accent: false,
                },
            },
            task_view_opened: StateConfig {
                enabled: true,
                appearance: AppearanceConfig {
                    mode: TaskbarMode::Blur,
                    color: "#101016".to_string(),
                    opacity: Some(OpacityValue::Float(0.65)),
                    borders: BorderSpec::Single("none".to_string()),
                    use_system_accent: false,
                },
            },
            battery_saver: StateConfig {
                enabled: false,
                appearance: AppearanceConfig {
                    mode: TaskbarMode::Clear,
                    color: "#00000000".to_string(),
                    opacity: None,
                    borders: BorderSpec::Single("none".to_string()),
                    use_system_accent: false,
                },
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum RuleCondition {
    #[default]
    Focused,
    Maximized,
    Visible,
    FocusedOrMaximized,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct RuleConfig {
    pub name: Option<String>,
    pub enabled: bool,
    pub process: Option<String>,
    pub class: Option<String>,
    pub title_contains: Option<String>,
    pub when: RuleCondition,
    pub monitors: Vec<String>,
    #[serde(flatten)]
    pub appearance: AppearanceConfig,
}

impl Default for RuleConfig {
    fn default() -> Self {
        Self {
            name: None,
            enabled: true,
            process: None,
            class: None,
            title_contains: None,
            when: RuleCondition::Focused,
            monitors: Vec::new(),
            appearance: AppearanceConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct MonitorOverrideConfig {
    pub enabled: bool,
    pub default: Option<AppearanceConfig>,
    pub maximized: Option<AppearanceConfig>,
}

impl Default for MonitorOverrideConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            default: None,
            maximized: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct TransitionsConfig {
    pub enabled: bool,
    pub duration_ms: u32,
    pub fps: u32,
}

impl Default for TransitionsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            duration_ms: 75,
            fps: 60,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct FiltersConfig {
    pub ignore_processes: Vec<String>,
    pub ignore_classes: Vec<String>,
}

impl Default for FiltersConfig {
    fn default() -> Self {
        Self {
            ignore_processes: vec![
                "wallpaper32.exe".to_string(),
                "wallpaper64.exe".to_string(),
                "rainmeter.exe".to_string(),
            ],
            ignore_classes: vec![
                "Progman".to_string(),
                "WorkerW".to_string(),
                "Shell_TrayWnd".to_string(),
                "Shell_SecondaryTrayWnd".to_string(),
                "Windows.UI.Core.CoreWindow".to_string(),
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ProcessPriority {
    Normal,
    #[default]
    BelowNormal,
    Idle,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    /// Fallback interval (ms) to re-assert composition if Explorer resets it.
    /// Set to `0` for 100% event-driven mode (zero periodic timer wakeups).
    pub keepalive_ms: u32,
    /// Coalesce rapid window events into a single evaluation (ms).
    pub debounce_ms: u32,
    /// Automatically reload config when the TOML file is edited.
    pub hot_reload: bool,
    /// Show the GlassBar icon in the system tray.
    pub show_tray_icon: bool,
    /// Restore Windows' native taskbar look cleanly on exit.
    pub restore_on_exit: bool,
    /// Track maximized/fullscreen/app states independently per monitor.
    pub per_monitor_states: bool,
    /// OS process scheduling priority.
    pub priority: ProcessPriority,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            keepalive_ms: 250,
            debounce_ms: 8,
            hot_reload: true,
            show_tray_icon: true,
            restore_on_exit: true,
            per_monitor_states: true,
            priority: ProcessPriority::BelowNormal,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct RawConfig {
    pub general: GeneralConfig,
    pub transitions: TransitionsConfig,
    pub states: StatesConfig,
    pub filters: FiltersConfig,
    pub monitors: HashMap<String, MonitorOverrideConfig>,
    pub rules: Vec<RuleConfig>,
}

/// Pre-resolved, lowercase-normalized rule for zero-allocation matching on hot paths.
#[derive(Debug, Clone)]
pub struct CompiledRule {
    pub process_lower: Option<String>,
    pub class_lower: Option<String>,
    pub title_lower: Option<String>,
    pub when: RuleCondition,
    pub monitors_lower: Vec<String>,
    pub appearance: ResolvedAppearance,
}

#[derive(Debug, Clone)]
pub struct CompiledMonitorOverride {
    pub enabled: bool,
    pub default: Option<ResolvedAppearance>,
    pub maximized: Option<ResolvedAppearance>,
}

#[derive(Debug, Clone)]
pub struct ResolvedState {
    pub enabled: bool,
    pub appearance: ResolvedAppearance,
}

/// Pre-compiled configuration used at runtime for fast, allocation-free evaluation.
#[derive(Debug, Clone)]
pub struct Config {
    pub general: GeneralConfig,
    pub transitions: TransitionsConfig,
    pub default: ResolvedAppearance,
    pub maximized: ResolvedState,
    pub fullscreen: ResolvedState,
    pub start_opened: ResolvedState,
    pub search_opened: ResolvedState,
    pub task_view_opened: ResolvedState,
    pub battery_saver: ResolvedState,
    pub ignore_processes_lower: Vec<String>,
    pub ignore_classes_lower: Vec<String>,
    pub monitors: HashMap<String, CompiledMonitorOverride>,
    pub rules: Vec<CompiledRule>,
}

fn normalize_non_empty(opt: Option<String>) -> Option<String> {
    opt.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_ascii_lowercase())
        }
    })
}

impl Config {
    pub fn compile(raw: RawConfig) -> Result<Self, String> {
        let mut monitors = HashMap::with_capacity(raw.monitors.len());
        for (key, m) in raw.monitors {
            let norm_key = normalize_monitor_key(&key);
            if norm_key.is_empty() {
                continue;
            }
            let default = match m.default {
                Some(a) => Some(a.resolve()?),
                None => None,
            };
            let maximized = match m.maximized {
                Some(a) => Some(a.resolve()?),
                None => None,
            };
            monitors.insert(
                norm_key,
                CompiledMonitorOverride {
                    enabled: m.enabled,
                    default,
                    maximized,
                },
            );
        }

        let mut rules = Vec::with_capacity(raw.rules.len());
        for r in raw.rules {
            if !r.enabled {
                continue;
            }
            let process_lower = normalize_non_empty(r.process);
            let class_lower = normalize_non_empty(r.class);
            let title_lower = normalize_non_empty(r.title_contains);
            if process_lower.is_none() && class_lower.is_none() && title_lower.is_none() {
                continue;
            }
            rules.push(CompiledRule {
                process_lower,
                class_lower,
                title_lower,
                when: r.when,
                monitors_lower: r
                    .monitors
                    .into_iter()
                    .map(|m| normalize_monitor_key(&m))
                    .filter(|m| !m.is_empty())
                    .collect(),
                appearance: r.appearance.resolve()?,
            });
        }

        let mut transitions = raw.transitions;
        transitions.fps = transitions.fps.clamp(15, 144);
        transitions.duration_ms = transitions.duration_ms.min(2000);

        let mut general = raw.general;
        general.debounce_ms = general.debounce_ms.clamp(4, 250);

        Ok(Self {
            general,
            transitions,
            default: raw.states.default.resolve()?,
            maximized: ResolvedState {
                enabled: raw.states.maximized.enabled,
                appearance: raw.states.maximized.appearance.resolve()?,
            },
            fullscreen: ResolvedState {
                enabled: raw.states.fullscreen.enabled,
                appearance: raw.states.fullscreen.appearance.resolve()?,
            },
            start_opened: ResolvedState {
                enabled: raw.states.start_opened.enabled,
                appearance: raw.states.start_opened.appearance.resolve()?,
            },
            search_opened: ResolvedState {
                enabled: raw.states.search_opened.enabled,
                appearance: raw.states.search_opened.appearance.resolve()?,
            },
            task_view_opened: ResolvedState {
                enabled: raw.states.task_view_opened.enabled,
                appearance: raw.states.task_view_opened.appearance.resolve()?,
            },
            battery_saver: ResolvedState {
                enabled: raw.states.battery_saver.enabled,
                appearance: raw.states.battery_saver.appearance.resolve()?,
            },
            ignore_processes_lower: raw
                .filters
                .ignore_processes
                .into_iter()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect(),
            ignore_classes_lower: raw
                .filters
                .ignore_classes
                .into_iter()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect(),
            monitors,
            rules,
        })
    }

    pub fn from_toml_str(s: &str) -> Result<Self, String> {
        let raw: RawConfig = toml::from_str(s).map_err(|e| format!("TOML parse error: {e}"))?;
        Self::compile(raw)
    }

    pub fn load_or_create(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("failed to create config dir: {e}"))?;
                }
            }
            create_default(path).map_err(|e| format!("failed to write default config: {e}"))?;
        }
        let text = read_config(path)
            .map_err(|e| format!("failed to read config '{}': {e}", path.display()))?;
        Self::from_toml_str(&text)
    }
}

pub fn normalize_monitor_key(raw: &str) -> String {
    raw.trim().trim_start_matches(r"\\.\").to_ascii_lowercase()
}

/// Resolve the default config path:
/// 1. `glassbar.toml` next to the executable (portable mode) if it already exists or exe dir is writable.
/// 2. Fallback to `%APPDATA%\glassbar\glassbar.toml`.
pub fn default_config_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let portable = dir.join("glassbar.toml");
            if portable.exists() {
                return portable;
            }
            let dir_str = dir.to_string_lossy().to_ascii_lowercase();
            if !dir_str.contains("\\program files") {
                return portable;
            }
        }
    }

    if let Ok(appdata) = std::env::var("APPDATA") {
        return PathBuf::from(appdata)
            .join("glassbar")
            .join("glassbar.toml");
    }

    PathBuf::from("glassbar.toml")
}

pub const DEFAULT_CONFIG_TOML: &str = include_str!("../glassbar.toml");

pub fn create_default(path: &Path) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = fs::File::create_new(path)?;
    file.write_all(DEFAULT_CONFIG_TOML.as_bytes())
}

pub fn read_config(path: &Path) -> std::io::Result<String> {
    use std::io::{Error, ErrorKind, Read};
    const LIMIT: u64 = 1024 * 1024;
    let file = fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    let mut text = String::new();
    file.take(LIMIT + 1).read_to_string(&mut text)?;
    if text.len() as u64 > LIMIT {
        return Err(Error::new(ErrorKind::InvalidData, "config exceeds 1 MiB"));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_hex_variants() {
        assert_eq!(
            Rgba::parse_hex("#00000000").unwrap(),
            Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 0
            }
        );
        assert_eq!(
            Rgba::parse_hex("#1e2a3b").unwrap(),
            Rgba {
                r: 0x1e,
                g: 0x2a,
                b: 0x3b,
                a: 0xff
            }
        );
        assert_eq!(
            Rgba::parse_hex("f08").unwrap(),
            Rgba {
                r: 0xff,
                g: 0x00,
                b: 0x88,
                a: 0xff
            }
        );
        assert_eq!(
            Rgba::parse_hex("#1234").unwrap(),
            Rgba {
                r: 0x11,
                g: 0x22,
                b: 0x33,
                a: 0x44
            }
        );
        assert!(Rgba::parse_hex("#12345").is_err());
        assert!(Rgba::parse_hex("#GGGGGG").is_err());
        assert!(Rgba::parse_hex("#🔥12345").is_err());
    }

    #[test]
    fn abgr_byte_order() {
        let c = Rgba {
            r: 0x11,
            g: 0x22,
            b: 0x33,
            a: 0x44,
        };
        assert_eq!(c.to_abgr(), 0x44332211);
    }

    #[test]
    fn opacity_validation() {
        assert_eq!(OpacityValue::Float(0.0).to_alpha().unwrap(), 0);
        assert_eq!(OpacityValue::Float(0.5).to_alpha().unwrap(), 128);
        assert_eq!(OpacityValue::Float(1.0).to_alpha().unwrap(), 255);
        assert_eq!(OpacityValue::Float(200.0).to_alpha().unwrap(), 200);
        assert_eq!(OpacityValue::Int(0).to_alpha().unwrap(), 0);
        assert_eq!(OpacityValue::Int(128).to_alpha().unwrap(), 128);
        assert_eq!(OpacityValue::Int(255).to_alpha().unwrap(), 255);
        assert!(OpacityValue::Int(256).to_alpha().is_err());
        assert!(OpacityValue::Float(-0.1).to_alpha().is_err());
        assert!(OpacityValue::Float(f32::NAN).to_alpha().is_err());
        assert!(OpacityValue::Float(f32::INFINITY).to_alpha().is_err());
        assert!(OpacityValue::Float(300.0).to_alpha().is_err());
    }

    #[test]
    fn border_validation() {
        assert_eq!(
            BorderFlags::from_spec(&BorderSpec::Single("none".into())).unwrap(),
            BorderFlags::NONE
        );
        assert_eq!(
            BorderFlags::from_spec(&BorderSpec::Single("top".into()))
                .unwrap()
                .0,
            BorderFlags::TOP
        );
        assert_eq!(
            BorderFlags::from_spec(&BorderSpec::List(vec!["left".into(), "right".into()]))
                .unwrap()
                .0,
            BorderFlags::LEFT | BorderFlags::RIGHT
        );
        assert!(BorderFlags::from_spec(&BorderSpec::Single("topp".into())).is_err());
    }

    #[test]
    fn default_toml_parses_cleanly() {
        let cfg = Config::from_toml_str(DEFAULT_CONFIG_TOML).expect("default config should parse");
        assert_eq!(cfg.default.mode, TaskbarMode::Clear);
        assert_eq!(cfg.default.color, Rgba::TRANSPARENT);
        assert_eq!(cfg.maximized.appearance.mode, TaskbarMode::Acrylic);
        assert_eq!(cfg.maximized.appearance.color.a, 199); // round(0.78 * 255)
    }

    #[test]
    fn ignores_legacy_usage_section_gracefully() {
        let legacy = format!("{DEFAULT_CONFIG_TOML}\n[usage]\nenabled = true\nrefresh_secs = 15\n");
        let cfg = Config::from_toml_str(&legacy).expect("legacy [usage] should be ignored");
        assert_eq!(cfg.default.mode, TaskbarMode::Clear);
    }

    #[test]
    fn rules_whitespace_only_are_dropped() {
        let toml_str = r##"
[[rules]]
process = "   "
title_contains = ""
mode = "opaque"
color = "#FF0000"

[[rules]]
enabled = false
process = "code.exe"
mode = "opaque"
color = "#1E1E1E"

[[rules]]
process = "  Code.EXE  "
when = "focused_or_maximized"
mode = "blur"
color = "#102030"
"##;
        let cfg = Config::from_toml_str(toml_str).unwrap();
        assert_eq!(cfg.rules.len(), 1);
        assert_eq!(cfg.rules[0].process_lower.as_deref(), Some("code.exe"));
        assert_eq!(cfg.rules[0].when, RuleCondition::FocusedOrMaximized);
    }

    #[test]
    fn rules_and_monitors_compile() {
        let toml_str = r##"
[monitors."\\\\.\\DISPLAY2"]
enabled = true
default = { mode = "blur", color = "#102030", opacity = 128, borders = ["top", "bottom"] }

[[rules]]
name = "Editor"
process = "Code.exe"
when = "maximized"
mode = "opaque"
color = "#1E1E1E"
use_system_accent = true
"##;
        let cfg = Config::from_toml_str(toml_str).unwrap();
        let m2 = cfg.monitors.get("display2").expect("normalized display2");
        let d2 = m2.default.unwrap();
        assert_eq!(d2.mode, TaskbarMode::Blur);
        assert_eq!(d2.color.a, 128);
        assert_eq!(d2.borders.0, BorderFlags::TOP | BorderFlags::BOTTOM);
        assert_eq!(cfg.rules.len(), 1);
        assert_eq!(cfg.rules[0].process_lower.as_deref(), Some("code.exe"));
        assert!(cfg.rules[0].appearance.use_system_accent);
    }

    #[test]
    fn load_or_create_relative_filename_no_parent_panic() {
        let temp_dir =
            std::env::temp_dir().join(format!("glassbar_test_rel_{}", std::process::id()));
        let _ = fs::create_dir_all(&temp_dir);
        let target = temp_dir.join("fresh.toml");
        let _ = fs::remove_file(&target);
        let cfg = Config::load_or_create(&target).expect("should create fresh config");
        assert_eq!(cfg.default.mode, TaskbarMode::Clear);
        assert!(target.exists());
        fs::write(&target, "keep this").unwrap();
        assert_eq!(
            create_default(&target).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(read_config(&target).unwrap(), "keep this");
        fs::write(&target, vec![b'x'; 1024 * 1024 + 1]).unwrap();
        assert!(read_config(&target).is_err());
        let _ = fs::remove_file(&target);
        let _ = fs::remove_dir(&temp_dir);
    }
}
