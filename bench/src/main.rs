//! Isolated benchmark for GlassBar release builds.
//!
//! Runs the real exe on a hidden desktop filled with a fake taskbar and fake windows, so the
//! user's taskbar and any running GlassBar are never touched. CPU is read from outside the
//! process with QueryProcessCycleTime. Styling calls are recorded by a small debugger that
//! breaks on SetWindowCompositionAttribute.
mod desk;
mod fuzz;
mod live;
mod probe;
mod scenario;
mod survey;
mod swca;
mod timeline;
mod trace;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize, d: usize| a.get(i).and_then(|s| s.parse().ok()).unwrap_or(d);
    match a.first().map(String::as_str) {
        Some("survey") => survey::run(arg(1, 20) as u64),
        Some("timeline") => timeline::run(arg(1, 1) == 1),
        Some("swca") => swca::run(),
        Some("host") => desk::host(arg(1, 1), arg(2, 12), arg(3, 198)),
        Some("cpu") => scenario::cpu(&a[1], arg(2, 12), arg(3, 198)),
        Some("fuzz") => fuzz::run(
            &a[1],
            arg(2, 1) as u64,
            arg(3, 250),
            a.get(4).map_or("250", |s| s.as_str()),
        ),
        Some("one") => probe::one_window(),
        Some("live") => live::run(&a[1], &a[2]),
        Some("probe") => probe::run(&a[1], &a[2..]),
        Some("idle") => scenario::idle(&a[1..]),
        Some("startup") => scenario::startup(&a[1..]),
        Some("latency") => scenario::latency(&a[1], arg(2, 12), arg(3, 198), arg(4, 40), arg(5, 0)),
        _ => eprintln!(
            "usage: glassbar-bench survey [secs] | cpu|latency <exe> [visible] [hidden] [reps]"
        ),
    }
}
