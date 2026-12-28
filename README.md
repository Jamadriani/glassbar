# GlassBar

[![GlassBar for Windows 10, illustrated with a clear taskbar over the ocean](https://glassbar.jamadri.fyi/preview.png)](https://glassbar.jamadri.fyi/)

[**Download GlassBar 1.1.0 for Windows 10 x64**](https://github.com/Jamadriani/glassbar/releases/download/v1.1.0/GlassBar-1.1.0-windows-x64.zip) · [Try the five styles](https://glassbar.jamadri.fyi/) · [Verify your download](https://github.com/Jamadriani/glassbar/blob/main/SECURITY.md#verify-a-download)

GlassBar lets your wallpaper show through the Windows 10 taskbar. Maximize a window and the bar switches to dark acrylic on that display. Restore the window and the wallpaper comes back. It runs in the notification area without an installer, admin access, an account or an internet connection.

## Get started

1. Download the **Windows x64 ZIP** from [Releases](https://github.com/Jamadriani/glassbar/releases). The executable is unsigned. [Check the SHA-256 hash](https://github.com/Jamadriani/glassbar/blob/main/SECURITY.md#verify-a-download) before opening it.
2. Right-click the ZIP, choose **Extract All** and select a permanent folder that only you can write to. Keep the included `glassbar.toml` beside `glassbar.exe`.
3. Open **glassbar.exe**. Look for the blue monitor icon near the clock. It may be under the hidden icons arrow.
4. Right-click the icon to pick a style. **Dynamic (Config)** follows your rules. Select **Start with Windows** only if you want it to run when you sign in.

This release targets the classic Explorer taskbar on Windows 10 x64 (Intel or AMD). Windows 11, ARM and third-party taskbar replacements are unsupported. GlassBar uses an undocumented Windows composition interface. Results can vary with the Windows build, theme and transparency settings.

## Pick a look

| Tray option | Effect |
| --- | --- |
| Clear | See the wallpaper behind your icons. |
| Blur | Soften the background. |
| Acrylic | Add a frosted tint. |
| Opaque | Use a solid color. |
| Pause (Native Windows) | Let Windows draw the taskbar. |

Tray overrides last for the running session. Select **Dynamic (Config)** to resume automatic changes. By default, Start and Search use acrylic, and Task View uses blur.

## Speed

[![Chart of 16 tests per version. Version 1.1.0 responds in a median of 0.8 ms and version 1.0.0 in 29 ms](https://glassbar.jamadri.fyi/speed.png)](https://glassbar.jamadri.fyi/#speed)

Each square is one maximize or restore on one Windows 10 PC. The time runs from Windows reporting the change to GlassBar's first response. The fade and your display come after that. See [all the numbers](https://glassbar.jamadri.fyi/#speed) or run the [benchmark](https://github.com/Jamadriani/glassbar/tree/main/bench) yourself.

## Customize

Double-click the tray icon or choose **Edit Config** to open the file in Notepad. Save to reload. For a permanent change, edit the existing section in [glassbar.toml](https://github.com/Jamadriani/glassbar/blob/main/glassbar.toml). For example, replace the existing maximized section with this one.

```toml
[states.maximized]
enabled = true
mode = "acrylic"
color = "#132A50"
opacity = 0.72
borders = "none"
```

To give a second display its own style, add the following section once.

```toml
[monitors.secondary]
enabled = true
default = { mode = "blur", color = "#102030", opacity = 0.35 }
```

You can also add one or more app rules at the end of the file. The first matching rule wins.

```toml
[[rules]]
process = "notepad.exe"
when = "focused"
mode = "opaque"
color = "#152238"
```

Use a decimal for opacity from `0.0` to `1.0`, or an integer from `0` to `255`. A malformed file keeps the last good settings during reload. On startup GlassBar falls back to the built-in defaults. Config files must be UTF-8 and no larger than 1 MiB.

## Command line

Run these in PowerShell from the extracted folder.

```powershell
.\glassbar.exe --help
.\glassbar.exe --preset blur
.\glassbar.exe --preset dynamic
.\glassbar.exe --reload
.\glassbar.exe --restore
.\glassbar.exe --init-config .\new.toml
.\glassbar.exe --config .\new.toml
```

Only one instance runs per session. Exit the existing instance before changing config paths. Use `--print-windows` locally to identify processes, classes and displays. **Its output includes window titles.** Remove private information before sharing diagnostics.

## Restore, update or remove

Choose **Restore Taskbar & Exit** with the default `restore_on_exit = true`. If the icon is missing, run `.\glassbar.exe --restore`. If another customization app is active, quit it before troubleshooting. A sign-out and sign-in resets Explorer if necessary.

To update, exit, back up your config, verify the new ZIP and replace the executable. There is no automatic updater. To uninstall, first uncheck **Start with Windows**, then exit and delete the extracted folder. Remove any custom config you created. A fallback config may also exist in `%APPDATA%\glassbar`.

## Build and contribute

See [Contributing](https://github.com/Jamadriani/glassbar/blob/main/CONTRIBUTING.md) for the Windows build, tests and packaging instructions. [Report a bug](https://github.com/Jamadriani/glassbar/issues/new/choose) or [report a vulnerability privately](https://github.com/Jamadriani/glassbar/security/advisories/new).

GlassBar is released under the [MIT License](https://github.com/Jamadriani/glassbar/blob/main/LICENSE). See [third-party notices](https://github.com/Jamadriani/glassbar/blob/main/THIRD-PARTY-NOTICES.txt) and [site credits](https://github.com/Jamadriani/glassbar/blob/main/ASSETS.md). GlassBar is independent of Microsoft.
