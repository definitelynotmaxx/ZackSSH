# Rebuilds the release binaries, copies them into dist\, regenerates the
# installer artwork and compiles dist\ZackSSH-Setup.exe with Inno Setup 6.
#
# Usage: powershell -NoProfile -ExecutionPolicy Bypass -File installer\build-installer.ps1
# Set $env:ISCC to override the ISCC.exe location.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$iscc = $env:ISCC
if (-not $iscc) {
    $candidates = @(
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
        (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
        (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe')
    )
    $iscc = $candidates | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
}
if (-not $iscc) {
    throw 'Inno Setup 6 (ISCC.exe) not found. Install it or set $env:ISCC.'
}

& powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'make-icon.ps1')
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

cargo build --workspace --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$dist = Join-Path $root 'dist'
New-Item -ItemType Directory -Force -Path $dist | Out-Null
Copy-Item (Join-Path $root 'target\release\zack-app.exe') (Join-Path $dist 'zack-app.exe') -Force
Copy-Item (Join-Path $root 'target\release\zack.exe') (Join-Path $dist 'zack.exe') -Force

& $iscc (Join-Path $PSScriptRoot 'zackssh.iss')
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$setup = Join-Path $dist 'ZackSSH-Setup.exe'
if (-not (Test-Path $setup)) { throw "ISCC finished but $setup is missing." }
Write-Host "built $setup ($((Get-Item $setup).Length) bytes)"
