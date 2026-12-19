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
$ExePath = Join-Path $Root "artifacts\publish\rust-win64\TwinAudio.exe"
$ScreenshotsDir = Join-Path $Root "docs\screenshots"
$SettingsDir = Join-Path $env:APPDATA "TwinAudio"
$SettingsPath = Join-Path $SettingsDir "settings-rust.json"
New-Item -ItemType Directory -Force -Path $ScreenshotsDir | Out-Null
New-Item -ItemType Directory -Force -Path $SettingsDir | Out-Null

function Capture-AppWindow([string]$Lang, [string]$Theme, [string]$OutFile) {
    $settings = @{
        buffer_latency_ms = 25
        auto_mirror_on_start = $false
        auto_reconnect = $true
        auto_switch_default_device = $true
        check_updates_on_start = $false
        language = $Lang
        theme = $Theme
    } | ConvertTo-Json
    Set-Content -Path $SettingsPath -Value $settings -Encoding UTF8

    $proc = Start-Process -FilePath $ExePath -PassThru
    $hwnd = [IntPtr]::Zero
    $rect = New-Object WinCapture+RECT
    for ($i = 0; $i -lt 50; $i++) {
        Start-Sleep -Milliseconds 200
        $proc.Refresh()
        if ($proc.MainWindowHandle -ne [IntPtr]::Zero) {
            [WinCapture]::GetWindowRect($proc.MainWindowHandle, [ref]$rect) | Out-Null
            if (($rect.Right - $rect.Left) -gt 400) {
                $hwnd = $proc.MainWindowHandle
                break
            }
        }
    }

    if ($hwnd -eq [IntPtr]::Zero) {
        $proc | Stop-Process -Force
        throw "Failed to find TwinAudio main window."
    }

    Start-Sleep -Milliseconds 1200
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
