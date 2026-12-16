<div align="center">
  <img src="docs/screenshots/twinaudio-logo.png" alt="TwinAudio Logo" width="110" />
  <h1>TwinAudio</h1>
  <p><strong>Stream identical Windows audio simultaneously to two USB headphones — plug &amp; play, low latency, zero external drivers.</strong></p>

  <p>
    <a href="https://github.com/dor2500/TwinAudio/releases/latest">
      <img src="https://img.shields.io/github/v/release/dor2500/TwinAudio?style=for-the-badge&color=38bdf8" alt="Latest Release" />
    </a>
    <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20(x64)-0ea5e9?style=for-the-badge" alt="Windows 10/11" />
    <img src="https://img.shields.io/badge/License-MIT-34d399?style=for-the-badge" alt="MIT License" />
  </p>
</div>

---

## Screenshots

<p align="center">
  <img src="docs/screenshots/main-window.png" alt="TwinAudio Main Window (English)" width="46%" />
  &nbsp;&nbsp;
  <img src="docs/screenshots/main-window-he.png" alt="TwinAudio Main Window (Hebrew / עברית)" width="46%" />
</p>

---

## Features

- **Dual USB Headphone Mirroring** — Connect 2 pairs of USB headphones to your laptop and hear the exact same audio on both simultaneously.
- **Native WASAPI Loopback Engine** — Uses Windows WASAPI shared-mode loopback + real-time resampling (`NAudio`), with automatic sample-rate & channel matching (no Virtual Audio Cable or Voicemeeter needed).
- **Low-Latency & Drift Protection** — Configurable sync buffer (10–100 ms, default 25 ms) with automatic clock-drift protection so audio stays in sync over long sessions.
- **Independent Volume & Mute** — Adjust volume (0%–150%) or mute the mirrored headphones independently without affecting the primary headphones.
- **Live Dual VU Meters** — Real-time peak meters for Headphones 1 and Headphones 2.
- **USB Hot-Plug & Auto-Reconnect** — Automatically detects when USB headphones are plugged in or unplugged and resumes mirroring seamlessly.
- **System Tray Support** — Minimize to the Windows system tray with quick Start/Stop controls.
- **Built-in GitHub Releases Updater** — Checks `dor2500/TwinAudio` releases on startup (or on demand), downloads `TwinAudio-Setup.exe`, and installs updates seamlessly.
- **Bilingual UI (English / עברית)** — Switch between English and Hebrew RTL with one click.

---

## Installation

1. Download **`TwinAudio-Setup.exe`** from the [Latest Release](https://github.com/dor2500/TwinAudio/releases/latest).
2. Run **`TwinAudio-Setup.exe`** (self-contained — no .NET runtime installation required).
3. Plug in both pairs of USB headphones.
4. Select **Headphones 1 (Primary Source)** and **Headphones 2 (Mirrored Output)**, then click **Start Mirroring**.

---

## Building from Source

### Prerequisites
- Windows 10/11 (x64)
- [.NET 8 SDK](https://dotnet.microsoft.com/download) (or newer)
- [Inno Setup 6](https://jrsoftware.org/isinfo.php) (to build `TwinAudio-Setup.exe`)

### Build & Package
```powershell
# Build & run in Release mode
dotnet run --project src/TwinAudio/TwinAudio.csproj -c Release

# Publish self-contained win-x64 + build TwinAudio-Setup.exe
powershell -ExecutionPolicy Bypass -File scripts/build-release.ps1 -Version "1.0.0"
```

The installer will be generated at `artifacts/installer/TwinAudio-Setup.exe`.

---

## License

MIT License — see [LICENSE](LICENSE).
