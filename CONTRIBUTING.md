# Contributing to GlassBar

Use Windows x64 and stable Rust. The published build uses the GNU toolchain. With rustup installed, run these commands from a clean checkout.

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal --component clippy,rustfmt
cargo +stable-x86_64-pc-windows-gnu fmt --all -- --check
cargo +stable-x86_64-pc-windows-gnu clippy --locked --all-targets -- -D warnings
cargo +stable-x86_64-pc-windows-gnu test --locked
cargo +stable-x86_64-pc-windows-gnu build --release --locked
```

Keep window hooks out of process, limit styling to top-level taskbars and preserve restoration on exit. No telemetry. Add tests for behavior changes and describe your verification in the pull request. Test desktop, maximized, multiple displays if available, hot reload, tray controls and exit on Windows 10. Never test a second build against an active GlassBar session unless you intend to control it.

The website is plain HTML and CSS under `docs/`. Serve it over HTTP to test fonts. Confirm keyboard selection, mobile layout, download links and reduced motion. Keep release URLs and checksums consistent across documents.

## Packaging

Use a clean checkout on Windows. Review the lockfile against RustSec and check the license files after dependency changes. From the project root run `./scripts/package.ps1` in PowerShell. It builds, stages an explicit list of files and creates a ZIP and checksums under `dist/`. Check the final archive for private information, scan it locally and verify it after downloading. Publish manually from the reviewed tag. No repository tokens are required for the build.

Report security concerns using [private vulnerability reporting](https://github.com/Jamadriani/glassbar/security/advisories/new).
