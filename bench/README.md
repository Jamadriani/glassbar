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
```

`..after Windows' event` in `latency` is GlassBar's own share. It is timed from inside the
maximizing process at the moment Windows raises the event. Run one benchmark at a time.
