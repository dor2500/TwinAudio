param(
    [string]$Version = "1.0.0"
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
$Proj = Join-Path $Root "src\TwinAudio\TwinAudio.csproj"
$PublishDir = Join-Path $Root "artifacts\publish\win-x64"
$IssPath = Join-Path $Root "installer\TwinAudio.iss"

Write-Host "Publishing TwinAudio v$Version (win-x64 self-contained)..." -ForegroundColor Cyan
if (Test-Path $PublishDir) {
    Remove-Item -Recurse -Force $PublishDir
}

dotnet publish $Proj `
    -c Release `
    -r win-x64 `
    --self-contained true `
    -p:PublishSingleFile=false `
    -p:Version=$Version `
    -p:AssemblyVersion="$Version.0" `
    -p:FileVersion="$Version.0" `
    -o $PublishDir

if ($LASTEXITCODE -ne 0) { throw "dotnet publish failed." }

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
Write-Host "Done! Installer created at: $SetupExe" -ForegroundColor Green
