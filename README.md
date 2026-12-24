<div align="center">
  <img src="docs/screenshots/twinaudio-logo.png" alt="TwinAudio Logo" width="120" />
  <h1>TwinAudio</h1>
  <p><a href="https://dor2500.github.io/TwinAudio/">Visit the TwinAudio website</a></p>
  <p><strong>Stream identical Windows audio simultaneously to 2, 3, or 10+ USB &amp; Bluetooth headphones or speakers — plug &amp; play, low latency, zero external drivers.</strong></p>
  <p dir="rtl"><strong>שידור שמע זהה ל-2, 3 או 10+ אוזניות ורמקולים (USB ובלוטוס) בו-זמנית ב-Windows — חבר והפעל, השהיה נמוכה, ללא דרייברים חיצוניים.</strong></p>

  <p>
    <a href="https://github.com/dor2500/TwinAudio/releases/latest">
      <img src="https://img.shields.io/github/v/release/dor2500/TwinAudio?style=for-the-badge&color=38bdf8" alt="Latest Release" />
    </a>
    <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20(x64)-0ea5e9?style=for-the-badge" alt="Windows 10/11" />
    <img src="https://img.shields.io/badge/Runtime-Self--Contained%20(.NET%208)-8b5cf6?style=for-the-badge" alt="Self-Contained" />
    <img src="https://img.shields.io/badge/License-MIT-34d399?style=for-the-badge" alt="MIT License" />
  </p>
</div>

---

## Screenshots / צילומי מסך

<p align="center">
  <img src="docs/screenshots/main-window.png" alt="TwinAudio Dark Mode (English)" width="32%" />
  &nbsp;
  <img src="docs/screenshots/main-window-light.png" alt="TwinAudio Light Mode (English)" width="32%" />
  &nbsp;
  <img src="docs/screenshots/main-window-he.png" alt="TwinAudio Hebrew RTL" width="32%" />
</p>

| Dark Mode (EN) | Light Mode (EN) | ממשק בעברית (RTL) |
|---|---|---|
| Sleek dark theme with live VU meters and unlimited outputs. | Clean light theme toggleable in one click (`☀️ Light` / `🌙 Dark`). | ממשק מלא בעברית מימין לשמאל, עם מצב כהה ובהיר. |

---

## What is TwinAudio? / מה זה TwinAudio?

**English:**
Windows normally allows only one playback device to receive system audio at a time. When two people want to watch a movie, listen to music, or play a game together on a laptop using **two pairs of USB headphones**, Windows has no built-in way to output to both simultaneously.

**TwinAudio** solves this natively in one lightweight app:
1. Plug in both pairs of USB headphones.
2. Select **Headphones 1 (Primary Source)** and **Headphones 2 (Mirrored Output)**.
3. Click **Start Mirroring** — both headphones immediately hear the exact same audio.

<div dir="rtl">

**עברית:**
כברירת מחדל, מערכת Windows מאפשרת להשמיע שמע רק להתקן שמע אחד בכל רגע. כשרוצים לחבר **שני זוגות אוזניות USB** ללפטופ ולשמוע את אותו סרט, מוזיקה או משחק בו-זמנית — אין לכך פתרון מובנה ב-Windows.

**TwinAudio** פותרת את זה בצורה פשוטה וישירה בלי להתקין דרייברים מסובכים כמו Voicemeeter או Virtual Audio Cable:
1. מחברים את שני זוגות אוזניות ה-USB ללפטופ.
2. בוחרים **אוזניות 1 (מקור ראשי)** ו-**אוזניות 2 (שידור מקביל)**.
3. לוחצים **הפעל שידור כפול** — ושני הזוגות שומעים מיד את אותו שמע בדיוק.

</div>

---

## How It Works Under the Hood / איך זה עובד טכנית

- **WASAPI Loopback Capture (`NAudio`):** Captures the exact audio stream rendered to **Headphones 1** in real time without modifying Windows default drivers.
- **Automatic Format & Channel Matching:** If Headphones 1 runs at `48 kHz / Stereo` and Headphones 2 runs at `44.1 kHz / Mono` (or any other combination), TwinAudio automatically resamples (`WdlResamplingSampleProvider`) and maps channels on the fly.
- **Clock-Drift Protection:** Monitors the `BufferedWaveProvider` duration and prevents buffer buildup over long listening sessions so audio stays tightly synced.
- **USB Hot-Plug Watcher (`IMMNotificationClient`):** Listens to Windows audio endpoint events. If a USB headset is unplugged and plugged back in, TwinAudio detects it immediately and resumes mirroring automatically.

---

## Detailed Feature Guide / פירוט מלא של היכולות

| Feature / תכונה | Description / הסבר |
|---|---|
| **Multi-Output List (`2, 3, 10+ Devices`)** | Add as many output devices as you want with **`+ Add Output`** or **`+ Add All`** (USB headphones, Bluetooth headsets, speakers, HDMI monitors) — each with its own card in a scrollable list. |
| **Per-Device & Per-Channel Volume (`L / R`)** | Control Master Volume, Mute, and **Left (`L`) / Right (`R`) channels independently** for the Primary Source and **every** Mirrored Output (up to `150%` gain on outputs). |
| **Live Dual VU Meters (`HP1` / `HP2`)** | Real-time peak meters confirming audio is actively captured and transmitted to both headphones. |
| **Sync Buffer (`10–300 ms`)** | Fine-tune latency vs. stability. Default is `25 ms` for USB, and automatically adapts (`≥ 60 ms` + WASAPI event/timer fallback) for Bluetooth A2DP headphones. |
| **Auto-Start & Auto-Reconnect** | Automatically starts mirroring when TwinAudio launches and reconnects whenever USB headphones are re-plugged. |
| **System Tray Mode** | Minimizing or closing the window keeps TwinAudio running in the Windows tray, with quick `Start/Stop sharing`, `Check for updates`, and `Exit` controls. Each can be turned off in **Preferences**. |
| **Built-in GitHub Releases Updater** | Checks `dor2500/TwinAudio` releases on startup (or via the `Updates` button), downloads `TwinAudio-Setup.exe` with a progress bar, and runs a silent upgrade + automatic restart. |
| **Virtual `TwinAudio` Output & Auto-Switch** | Automatically switches Windows' default audio output to your Primary Source (e.g. a virtual **`TwinAudio`** device via VB-Cable) when mirroring starts, and restores your previous output when you stop. |
| **Dark & Light Themes (`🌙 / ☀️`)** | Switch seamlessly between Dark Mode and Light Mode in one click. |
| **Bilingual UI (`EN` / `עברית`)** | Instant one-click switch between English and full RTL Hebrew. |

---

## Installation / התקנה

1. Download **`TwinAudio-Setup.exe`** from the [**Latest Release**](https://github.com/dor2500/TwinAudio/releases/latest).
2. Run **`TwinAudio-Setup.exe`** and follow the setup wizard.
   - Completely **self-contained** (`win-x64`) — **no .NET installation required**.
   - Optional desktop shortcut and "Start with Windows" checkbox included.
3. Plug in both USB headphones and launch **TwinAudio**.

---

## Building from Source / בנייה מקוד המקור

### Prerequisites
- Windows 10 or Windows 11 (x64)
- [.NET 8 SDK](https://dotnet.microsoft.com/download) (or newer)
- [Inno Setup 6](https://jrsoftware.org/isinfo.php) (to compile `TwinAudio-Setup.exe`)

### Commands
```powershell
# Run in Release mode
dotnet run --project src/TwinAudio/TwinAudio.csproj -c Release

# Publish self-contained win-x64 + build TwinAudio-Setup.exe
powershell -ExecutionPolicy Bypass -File scripts/build-release.ps1 -Version "1.0.0"
```

The installer will be output to `artifacts/installer/TwinAudio-Setup.exe`.

---

## License

MIT License — see [LICENSE](LICENSE).

## תנאי שימוש ופרטיות | Terms and Privacy

[תנאי שימוש | Terms of Use](TERMS.md) · [מדיניות פרטיות | Privacy Policy](PRIVACY.md)
