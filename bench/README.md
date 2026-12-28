# GlassBar benchmark

Runs a real release exe on a hidden desktop with a fake taskbar and fake windows. The live
taskbar and any running GlassBar are not touched.

```powershell
cd bench; cargo build --release
$b = ".\target\release\glassbar-bench.exe"
& $b latency <exe> [visible] [hidden] [reps] [busy_threads]   # reaction time and fade frames
& $b cpu <exe> [visible] [hidden]                             # CPU cycles per kind of event
& $b idle <exe> [<exe>...]                                    # idle cost, builds interleaved
& $b startup <exe> [<exe>...]                                 # launch, reload, --preset
& $b fuzz <exe> <seed> <steps> <keepalive_ms>                 # same seed must log the same for two builds
& $b probe <exe> console alpha dragpeer ...                   # awkward cases, see src/probe.rs
& $b live <exe> <output folder>                               # REAL desktop and input, see below
```

`..after Windows' event` in `latency` is GlassBar's own share. It is timed from inside the
maximizing process at the moment Windows raises the event. Run one benchmark at a time.

`live` is the exception. It takes over the mouse and keyboard, minimizes your maximized windows and
restores them afterwards. Close GlassBar first. It expects one 1920×1080 display, and its
screenshots show your taskbar. The reaction chart on the website comes from this command.
