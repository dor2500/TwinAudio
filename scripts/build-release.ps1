param(
    [string]$Version = "3.2.5"
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
$RustDir = Join-Path $Root "src-rust"
$PublishDir = Join-Path $Root "artifacts\publish\rust-win64"
$IssPath = Join-Path $Root "installer\TwinAudio.iss"
$Cargo = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe"

if (-not (Test-Path $Cargo)) { $Cargo = "cargo" }

Write-Host "Building TwinAudio v$Version (Rust native win-x64 release)..." -ForegroundColor Cyan
Push-Location $RustDir
try {
    & $Cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed." }
}
finally {
    Pop-Location
}

if (Test-Path $PublishDir) {
    Remove-Item -Recurse -Force $PublishDir
}
New-Item -ItemType Directory -Force -Path $PublishDir | Out-Null

$BuiltExe = Join-Path $RustDir "target\release\twinaudio.exe"
$TargetExe = Join-Path $PublishDir "TwinAudio.exe"
Copy-Item -Force $BuiltExe $TargetExe

$IsccPaths = @(
    "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
    "C:\Program Files\Inno Setup 6\ISCC.exe",
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
)

$Iscc = $IsccPaths | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $Iscc) {
    throw "Inno Setup 6 (ISCC.exe) not found."
}

Write-Host "Building TwinAudio-Setup.exe..." -ForegroundColor Cyan
& $Iscc "/DMyAppVersion=$Version" $IssPath
if ($LASTEXITCODE -ne 0) { throw "ISCC failed." }

$SetupExe = Join-Path $Root "artifacts\installer\TwinAudio-Setup.exe"
Write-Host "Done! Native Rust installer created at: $SetupExe" -ForegroundColor Green
