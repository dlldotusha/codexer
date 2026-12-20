param(
    [Parameter(Mandatory)]
    [ValidateSet('x86_64-win7-windows-msvc', 'i686-win7-windows-msvc')]
    [string] $Target
)

# Run on an x64 Windows host with Visual Studio C++ x86/x64 tools and rustup.
# Tier 3 targets have no prebuilt std. Rebuild it and link the CRT statically.
$ErrorActionPreference = 'Stop'
$toolchain = 'nightly-2026-09-10'
$oldFlags = $env:RUSTFLAGS
$oldPayload = $env:CODEXER_PAYLOAD
Push-Location (Join-Path $PSScriptRoot '..')
try {
    rustup toolchain install $toolchain --profile minimal --component rust-src --no-self-update
    if ($LASTEXITCODE) { throw 'Failed to install Rust with rust-src' }
    $env:RUSTFLAGS = "$oldFlags -C target-feature=+crt-static".Trim()
    cargo "+$toolchain" build --release --locked -Z build-std --target $Target
    if ($LASTEXITCODE) { throw "Build failed for $Target" }

    $output = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
    $exe = Join-Path $output "$Target/release/codexer.exe"
    $env:CODEXER_PAYLOAD = (Resolve-Path $exe).Path
    cargo "+$toolchain" build --release --locked -Z build-std --target $Target --features installer --bin codexer-setup
    if ($LASTEXITCODE) { throw "Installer build failed for $Target" }
    $setup = Join-Path $output "$Target/release/codexer-setup.exe"
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
    $dumpbin = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -find 'VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe' | Select-Object -First 1
    if (!$dumpbin) { throw 'dumpbin.exe not found' }

    # Guard against common post-7 imports. A native Windows 7 test is still needed.
    $imports = & $dumpbin /nologo /imports $exe $setup
    if ($LASTEXITCODE) { throw "Could not read imports for $exe" }
    $unsupported = $imports -match '\b(FindPackagesByPackageFamily|GetPackagePathByFullName|GetSystemTimePreciseAsFileTime|WaitOnAddress|WakeByAddressSingle|WakeByAddressAll|ProcessPrng|VCRUNTIME\w*\.dll|ucrtbase\.dll|api-ms-win-crt-[\w-]+\.dll)\b'
    if ($unsupported) { throw "Unexpected Windows 7 imports in ${exe}: $unsupported" }
    & $exe --version
    if ($LASTEXITCODE) { throw "Smoke test failed for $exe" }
} finally {
    $env:RUSTFLAGS = $oldFlags
    $env:CODEXER_PAYLOAD = $oldPayload
    Pop-Location
}
