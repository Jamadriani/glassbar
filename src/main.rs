#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accent;
mod app;
mod config;
mod detector;
mod hooks;
#[cfg(test)]
mod test_windows;
mod tray;

use crate::accent::{discover_taskbars, restore_taskbar_hwnd};
use crate::config::{default_config_path, Config, TaskbarMode, DEFAULT_CONFIG_TOML};
use crate::tray::to_wide_null;
use std::path::PathBuf;
use std::ptr::null;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows_sys::Win32::System::Threading::CreateMutexW;

const SINGLE_INSTANCE_MUTEX: &str = "Local\\GlassBar_SingleInstance_v1";

fn attach_parent_console() {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn absolutize_path(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        return path;
    }
    match std::env::current_dir() {
        Ok(cwd) => cwd.join(path),
        Err(_) => path,
    }
}

fn print_help() {
    println!(
        "GlassBar v{} — Ultra-lightweight Transparent Taskbar for Windows 10

USAGE:
    glassbar.exe [OPTIONS]

OPTIONS:
    --config <PATH>          Use a specific glassbar.toml configuration file
    --preset <MODE>          Override mode (clear|blur|acrylic|opaque|normal|dynamic)
                             If GlassBar is already running, updates the live instance.
    --reload                 Signal the running GlassBar instance to reload its config
    --quit, --restore        Restore native Windows taskbar and exit the running instance
    --init-config [PATH]     Create a new config without overwriting existing files
    --print-windows          List detected taskbars, monitors, and visible windows (for rules)
    -h, --help               Show this help message
    -V, --version            Show version",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    let mut config_override: Option<PathBuf> = None;
    let mut preset_arg: Option<Option<TaskbarMode>> = None;
    let mut cmd_reload = false;
    let mut cmd_quit = false;
    let mut cmd_init_config: Option<Option<PathBuf>> = None;
    let mut cmd_print_windows = false;
    let mut cmd_help = false;
    let mut cmd_version = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => cmd_help = true,
            "-V" | "--version" => cmd_version = true,
            "--reload" => cmd_reload = true,
            "--quit" | "--restore" => cmd_quit = true,
            "--print-windows" => cmd_print_windows = true,
            "--config" => {
                if let Some(p) = args.get(i + 1) {
                    config_override = Some(absolutize_path(PathBuf::from(p)));
                    i += 1;
                } else {
                    attach_parent_console();
                    eprintln!("error: --config requires a file path");
                    std::process::exit(2);
                }
            }
            "--preset" => {
                if let Some(val) = args.get(i + 1) {
                    if val.eq_ignore_ascii_case("dynamic") {
                        preset_arg = Some(None);
                    } else if let Some(mode) = TaskbarMode::from_cli(val) {
                        preset_arg = Some(Some(mode));
                    } else {
                        attach_parent_console();
                        eprintln!(
                            "error: unknown preset '{val}' (expected: clear, blur, acrylic, opaque, normal, dynamic)"
                        );
                        std::process::exit(2);
                    }
                    i += 1;
                } else {
                    attach_parent_console();
                    eprintln!("error: --preset requires a mode name");
                    std::process::exit(2);
                }
            }
            "--init-config" => {
                let next_path = args
                    .get(i + 1)
                    .filter(|s| !s.starts_with('-'))
                    .map(|p| absolutize_path(PathBuf::from(p)));
                if next_path.is_some() {
                    i += 1;
                }
                cmd_init_config = Some(next_path);
            }
            unknown => {
                attach_parent_console();
                eprintln!("error: unknown argument '{unknown}' (use --help)");
                std::process::exit(2);
            }
        }
        i += 1;
    }

    if cmd_help {
        attach_parent_console();
        print_help();
        return;
    }

    if cmd_version {
        attach_parent_console();
        println!("glassbar {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    if cmd_print_windows {
        attach_parent_console();
        detector::print_diagnostics();
        return;
    }

    if let Some(maybe_path) = cmd_init_config {
        attach_parent_console();
        let target = maybe_path
            .or(config_override)
            .unwrap_or_else(default_config_path);
        if let Some(parent) = target.parent() {
            if !parent.as_os_str().is_empty() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    eprintln!("Failed to create directory {}: {e}", parent.display());
                    std::process::exit(1);
                }
            }
        }
        match config::create_default(&target) {
            Ok(()) => println!("Wrote default config to {}", target.display()),
            Err(e) => {
                eprintln!("Failed to write {}: {e}", target.display());
                std::process::exit(1);
            }
        }
        return;
    }

    if cmd_quit {
        attach_parent_console();
        if app::quit_running_instance(2500) {
            println!("Signaled running GlassBar instance to restore taskbar and exit.");
        } else {
            for tb in discover_taskbars() {
                restore_taskbar_hwnd(tb.hwnd);
            }
            println!("No running instance found; restored native Windows taskbar.");
        }
        return;
    }

    if cmd_reload {
        attach_parent_console();
        if app::send_ipc_to_running(app::WM_IPC_RELOAD, 0) {
            println!("Signaled running GlassBar instance to reload config.");
        } else {
            eprintln!("No running GlassBar instance found.");
            std::process::exit(1);
        }
        return;
    }

    // If `--preset` was passed and an instance is already running, update it live.
    if let Some(mode) = preset_arg {
        if app::send_ipc_to_running(app::WM_IPC_SET_PRESET, app::encode_preset_wparam(mode)) {
            attach_parent_console();
            println!(
                "Updated running GlassBar preset to {}.",
                mode.map(|m| m.as_str()).unwrap_or("dynamic")
            );
            return;
        }
    }

    // Single-instance mutex guard so two copies never fight over the taskbar.
    let mutex_name = to_wide_null(SINGLE_INSTANCE_MUTEX);
    let mutex_handle = unsafe { CreateMutexW(null(), 0, mutex_name.as_ptr()) };
    if mutex_handle.is_null() {
        attach_parent_console();
        eprintln!("Could not acquire the GlassBar session mutex.");
        std::process::exit(1);
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        attach_parent_console();
        println!("GlassBar is already running (check the system tray).");
        if !mutex_handle.is_null() {
            unsafe {
                CloseHandle(mutex_handle);
            }
        }
        return;
    }

    let custom_config = config_override.is_some();
    let config_path = config_override.unwrap_or_else(default_config_path);

    let cfg = match Config::load_or_create(&config_path) {
        Ok(c) => c,
        Err(err) => {
            attach_parent_console();
            eprintln!("Config error in {}: {err}", config_path.display());
            eprintln!("Falling back to built-in defaults.");
            Config::from_toml_str(DEFAULT_CONFIG_TOML).expect("built-in default config is valid")
        }
    };

    let initial_override = preset_arg.flatten();
    if let Err(err) = app::run(config_path, custom_config, cfg, initial_override) {
        attach_parent_console();
        eprintln!("GlassBar fatal error: {err}");
        if !mutex_handle.is_null() {
            unsafe {
                CloseHandle(mutex_handle);
            }
        }
        std::process::exit(1);
    }

    if !mutex_handle.is_null() {
        unsafe {
            CloseHandle(mutex_handle);
        }
    }
}
