Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms

Add-Type @"
using System;
using System.Runtime.InteropServices;

public class WinCapture {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT {
        public int Left;
        public int Top;
        public int Right;
        public int Bottom;
    }

    [DllImport("user32.dll")]
    public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);

    [DllImport("user32.dll")]
    public static extern bool SetForegroundWindow(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool PrintWindow(IntPtr hWnd, IntPtr hdcBlt, uint nFlags);

    [DllImport("user32.dll")]
    public static extern bool SetProcessDPIAware();
}
"@

[WinCapture]::SetProcessDPIAware() | Out-Null

$Root = Split-Path -Parent $PSScriptRoot
$ExePath = Join-Path $Root "artifacts\publish\win-x64\TwinAudio.exe"
$ScreenshotsDir = Join-Path $Root "docs\screenshots"
$SettingsDir = Join-Path $env:APPDATA "TwinAudio"
$SettingsPath = Join-Path $SettingsDir "settings.json"
New-Item -ItemType Directory -Force -Path $ScreenshotsDir | Out-Null
New-Item -ItemType Directory -Force -Path $SettingsDir | Out-Null

function Capture-AppWindow([string]$Lang, [string]$Theme, [string]$OutFile) {
    $settings = @{
        SecondaryVolume = 1.0
        IsSecondaryMuted = $false
        BufferLatencyMs = 25
        AutoMirrorOnStart = $false
        AutoReconnect = $true
        MinimizeToTray = $false
        CheckUpdatesOnStart = $false
        Language = $Lang
        Theme = $Theme
    } | ConvertTo-Json
    Set-Content -Path $SettingsPath -Value $settings -Encoding UTF8

    $proc = Start-Process -FilePath $ExePath -PassThru
    $hwnd = [IntPtr]::Zero
    for ($i = 0; $i -lt 40; $i++) {
        Start-Sleep -Milliseconds 200
        $proc.Refresh()
        if ($proc.MainWindowHandle -ne [IntPtr]::Zero) {
            $hwnd = $proc.MainWindowHandle
            break
        }
    }

    if ($hwnd -eq [IntPtr]::Zero) {
        $proc | Stop-Process -Force
        throw "Failed to find TwinAudio main window."
    }

    Start-Sleep -Milliseconds 700
    [WinCapture]::SetForegroundWindow($hwnd) | Out-Null
    Start-Sleep -Milliseconds 200

    $rect = New-Object WinCapture+RECT
    [WinCapture]::GetWindowRect($hwnd, [ref]$rect) | Out-Null
    $width = $rect.Right - $rect.Left
    $height = $rect.Bottom - $rect.Top

    $bmp = New-Object System.Drawing.Bitmap($width, $height)
    $gfx = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $gfx.GetHdc()
    [WinCapture]::PrintWindow($hwnd, $hdc, 2) | Out-Null
    $gfx.ReleaseHdc($hdc)
    $gfx.Dispose()

    $bmp.Save($OutFile, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()

    $proc | Stop-Process -Force
    Start-Sleep -Milliseconds 400
    Write-Host "Captured $OutFile ($width x $height)"
}

Capture-AppWindow "en" "dark" (Join-Path $ScreenshotsDir "main-window.png")
Capture-AppWindow "en" "light" (Join-Path $ScreenshotsDir "main-window-light.png")
Capture-AppWindow "he" "dark" (Join-Path $ScreenshotsDir "main-window-he.png")
