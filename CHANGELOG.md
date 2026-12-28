# Changelog

## 1.1.0 · 2026-12-28

- Start changing the taskbar about 0.8 ms after Windows reports a maximized window, down from about 29 ms. Median of 16 on one PC.
- Keep reacting while other programs use every core. 1.0.0 could stay stuck until they finished.
- Draw every frame of a transition instead of about half of them.
- Ignore window events that cannot change the taskbar. Dragging a window no longer costs measurable CPU. Each maximize costs about 15% more.
- Style the taskbar at launch without waiting for the notification area.
- Fix a wrong process name in app rules after Windows reused a process ID.

## 1.0.0 · 2026-12-27

First public release for Windows 10 x64.

- Choose clear, blur, acrylic, opaque or native Windows styling from the notification area.
- Switch automatically for maximized windows, Start, Search and Task View. Configure optional fullscreen and battery saver behavior.
- Set per-monitor styles and app rules, adjust tints and transitions, and reload settings on save.
- Restore the default appearance on exit, recover after Explorer restarts and optionally start at sign-in.
- Control the running instance from the command line. Open configs in system Notepad and create new files without overwriting existing ones.

The binary is unsigned. See [the security policy](https://github.com/Jamadriani/glassbar/blob/main/SECURITY.md) for verification and reporting.
