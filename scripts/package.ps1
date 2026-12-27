# Run from the repository root with stable Windows GNU Rust installed.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$toolchain = 'stable-x86_64-pc-windows-gnu'
$version = (Get-Content Cargo.toml | Select-String '^version = "([0-9]+\.[0-9]+\.[0-9]+)"$').Matches[0].Groups[1].Value
$oldFlags = $env:RUSTFLAGS
$root = (Get-Location).Path
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }
$stage = Join-Path $root "dist/GlassBar-$version-windows-x64"
$zip = "$stage.zip"
if ((Test-Path $stage) -or (Test-Path $zip)) { throw 'Move the old staged release and ZIP before packaging.' }
if ("$root$cargoHome$rustupHome" -match '\s') { throw 'Use build and Rust directories without spaces for path remapping.' }
try {
    cargo "+$toolchain" fmt --all -- --check
    if ($LASTEXITCODE) { throw 'Formatting failed' }
    cargo "+$toolchain" clippy --locked --all-targets -- -D warnings
    if ($LASTEXITCODE) { throw 'Lint failed' }
    cargo "+$toolchain" test --locked
    if ($LASTEXITCODE) { throw 'Tests failed' }
    $env:RUSTFLAGS = "--remap-path-prefix=$root=glassbar --remap-path-prefix=$cargoHome=cargo --remap-path-prefix=$rustupHome=rustup -C link-arg=-Wl,--no-insert-timestamp"
    cargo "+$toolchain" build --release --locked
    if ($LASTEXITCODE) { throw 'Build failed' }
} finally { $env:RUSTFLAGS = $oldFlags }

$exe = Join-Path $root 'target/release/glassbar.exe'
$bytes = [IO.File]::ReadAllBytes($exe)
foreach ($encoding in @([Text.Encoding]::ASCII, [Text.Encoding]::Unicode)) {
    $text = $encoding.GetString($bytes)
    foreach ($marker in @($env:USERPROFILE, $root, $cargoHome, $rustupHome)) {
        if ($text.IndexOf($marker, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
            throw 'Build contains a local path'
        }
    }
}
New-Item -ItemType Directory -Path $stage | Out-Null
Copy-Item -LiteralPath $exe, 'glassbar.toml', 'LICENSE', 'README.md', 'SECURITY.md', 'CHANGELOG.md', 'THIRD-PARTY-NOTICES.txt' -Destination $stage
# Keep the toolchain's own library credits with the distributed binary.
$sysroot = rustc "+$toolchain" --print sysroot
if ($LASTEXITCODE) { throw 'Missing Rust toolchain' }
$credits = Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $sysroot 'share/doc/rust/COPYRIGHT-library.html')
$plain = [Net.WebUtility]::HtmlDecode(($credits -replace '<[^>]*>', ''))
[IO.File]::WriteAllText((Join-Path $stage 'RUST-LIBRARY-NOTICES.txt'), ($plain -replace '(\r?\n\s*){3,}', ([Environment]::NewLine + [Environment]::NewLine)))
Compress-Archive -LiteralPath $stage -DestinationPath $zip
$lines = foreach ($path in @($zip, (Join-Path $stage 'glassbar.exe'))) {
    $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $(Split-Path -Leaf $path)"
}
$lines | Set-Content -Encoding ASCII -Path dist/SHA256SUMS.txt
$lines
