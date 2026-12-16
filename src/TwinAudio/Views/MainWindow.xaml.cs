using System.ComponentModel;
using System.Diagnostics;
using System.Drawing;
using System.Windows;
using System.Windows.Media;
using System.Windows.Threading;
using TwinAudio.Models;
using TwinAudio.Services;
using Forms = System.Windows.Forms;
using MediaColor = System.Windows.Media.Color;

namespace TwinAudio.Views;

public partial class MainWindow : Window
{
    private readonly SettingsService _settingsService = new();
    private readonly DeviceWatcherService _deviceWatcher = new();
    private readonly AudioMirrorService _mirrorService = new();
    private readonly UpdateService _updateService = new();
    private readonly DispatcherTimer _meterTimer;

    private AppSettings _settings;
    private IReadOnlyList<AudioDeviceInfo> _devices = [];
    private ReleaseInfo? _availableRelease;
    private Forms.NotifyIcon? _trayIcon;
    private Forms.ToolStripMenuItem? _trayToggleItem;
    private bool _isInitializing = true;
    private bool _isClosingForExit;
    private bool _wantsMirroring;

    public MainWindow()
    {
        InitializeComponent();

        _settings = _settingsService.Load();
        VersionText.Text = UpdateService.CurrentVersionString;

        _meterTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(45) };
        _meterTimer.Tick += MeterTimer_Tick;

        _deviceWatcher.DevicesChanged += OnDevicesChanged;
        _mirrorService.StateChanged += OnMirrorStateChanged;

        SetupTrayIcon();
        ApplySettingsToUi();
        ApplyLocalization();
        RefreshDeviceList();

        _isInitializing = false;

        Loaded += MainWindow_Loaded;
    }

    private async void MainWindow_Loaded(object sender, RoutedEventArgs e)
    {
        _meterTimer.Start();

        if (_settings.AutoMirrorOnStart)
        {
            TryStartMirroring(silentIfMissing: true);
        }

        if (_settings.CheckUpdatesOnStart)
        {
            await CheckUpdatesAsync(silentIfUpToDate: true);
        }
    }

    private void SetupTrayIcon()
    {
        Icon? icon = null;
        try
        {
            var streamInfo = System.Windows.Application.GetResourceStream(
                new Uri("pack://application:,,,/Assets/TwinAudio.ico"));
            if (streamInfo is not null)
            {
                icon = new Icon(streamInfo.Stream);
            }
        }
        catch
        {
            icon = SystemIcons.Application;
        }

        _trayToggleItem = new Forms.ToolStripMenuItem("Start Mirroring", null, (_, _) =>
            Dispatcher.Invoke(ToggleMirroring));

        var menu = new Forms.ContextMenuStrip();
        menu.Items.Add("Open TwinAudio", null, (_, _) => Dispatcher.Invoke(RestoreFromTray));
        menu.Items.Add(_trayToggleItem);
        menu.Items.Add(new Forms.ToolStripSeparator());
        menu.Items.Add("Check for Updates", null, async (_, _) =>
            await Dispatcher.InvokeAsync(() => CheckUpdatesAsync(silentIfUpToDate: false)));
        menu.Items.Add("Exit", null, (_, _) => Dispatcher.Invoke(ExitApplication));

        _trayIcon = new Forms.NotifyIcon
        {
            Icon = icon ?? SystemIcons.Application,
            Text = "TwinAudio — Dual USB & Bluetooth Headphones",
            Visible = true,
            ContextMenuStrip = menu
        };
        _trayIcon.DoubleClick += (_, _) => Dispatcher.Invoke(RestoreFromTray);
    }

    private void RestoreFromTray()
    {
        Show();
        WindowState = WindowState.Normal;
        Activate();
    }

    private void ExitApplication()
    {
        _isClosingForExit = true;
        _meterTimer.Stop();
        _mirrorService.Dispose();
        _deviceWatcher.Dispose();
        if (_trayIcon is not null)
        {
            _trayIcon.Visible = false;
            _trayIcon.Dispose();
            _trayIcon = null;
        }
        System.Windows.Application.Current.Shutdown();
    }

    private void ApplySettingsToUi()
    {
        PrimaryVolumeSlider.Value = Math.Clamp(_settings.PrimaryVolume * 100.0, 0, 100);
        PrimaryVolumePercentText.Text = $"{(int)PrimaryVolumeSlider.Value}%";
        PrimaryLeftSlider.Value = Math.Clamp(_settings.PrimaryLeftVolume * 100.0, 0, 100);
        PrimaryLeftText.Text = $"{(int)PrimaryLeftSlider.Value}%";
        PrimaryRightSlider.Value = Math.Clamp(_settings.PrimaryRightVolume * 100.0, 0, 100);
        PrimaryRightText.Text = $"{(int)PrimaryRightSlider.Value}%";

        VolumeSlider.Value = Math.Clamp(_settings.SecondaryVolume * 100.0, 0, 150);
        VolumePercentText.Text = $"{(int)VolumeSlider.Value}%";
        SecondaryLeftSlider.Value = Math.Clamp(_settings.SecondaryLeftVolume * 100.0, 0, 100);
        SecondaryLeftText.Text = $"{(int)SecondaryLeftSlider.Value}%";
        SecondaryRightSlider.Value = Math.Clamp(_settings.SecondaryRightVolume * 100.0, 0, 100);
        SecondaryRightText.Text = $"{(int)SecondaryRightSlider.Value}%";

        _mirrorService.Volume = _settings.SecondaryVolume;
        _mirrorService.LeftVolume = _settings.SecondaryLeftVolume;
        _mirrorService.RightVolume = _settings.SecondaryRightVolume;
        _mirrorService.IsMuted = _settings.IsSecondaryMuted;

        LatencySlider.Value = Math.Clamp(_settings.BufferLatencyMs, 10, 300);
        LatencyValueText.Text = $"{(int)LatencySlider.Value} ms";
        _mirrorService.LatencyMs = (int)LatencySlider.Value;

        AutoStartCheck.IsChecked = _settings.AutoMirrorOnStart;
        AutoReconnectCheck.IsChecked = _settings.AutoReconnect;
        MinimizeTrayCheck.IsChecked = _settings.MinimizeToTray;
        CheckUpdatesCheck.IsChecked = _settings.CheckUpdatesOnStart;

        UpdateMuteButtonsText();
    }

    private void RefreshDeviceList()
    {
        var prevPrimaryId = (PrimaryDeviceCombo.SelectedItem as AudioDeviceInfo)?.Id ?? _settings.PrimaryDeviceId;
        var prevSecondaryId = (SecondaryDeviceCombo.SelectedItem as AudioDeviceInfo)?.Id ?? _settings.SecondaryDeviceId;

        _devices = _deviceWatcher.GetPlaybackDevices();

        _isInitializing = true;
        PrimaryDeviceCombo.ItemsSource = _devices;
        SecondaryDeviceCombo.ItemsSource = _devices;

        var primaryMatch = _devices.FirstOrDefault(d => d.Id == prevPrimaryId)
                           ?? _devices.FirstOrDefault(d => d.IsDefault)
                           ?? _devices.FirstOrDefault();

        var secondaryMatch = _devices.FirstOrDefault(d => d.Id == prevSecondaryId && d.Id != primaryMatch?.Id)
                             ?? _devices.FirstOrDefault(d => (d.IsUsb || d.IsBluetooth) && d.Id != primaryMatch?.Id)
                             ?? _devices.FirstOrDefault(d => d.Id != primaryMatch?.Id);

        PrimaryDeviceCombo.SelectedItem = primaryMatch;
        SecondaryDeviceCombo.SelectedItem = secondaryMatch;
        SyncPrimarySlidersFromEndpoint(primaryMatch);
        _isInitializing = false;

        UpdateDeviceFormatBadges();
        UpdateStatusUi();
    }

    private void SyncPrimarySlidersFromEndpoint(AudioDeviceInfo? primary)
    {
        if (primary is null) return;
        var (master, left, right, muted) = _deviceWatcher.GetEndpointVolume(primary.Id);
        _settings.PrimaryVolume = master;
        _settings.PrimaryLeftVolume = left;
        _settings.PrimaryRightVolume = right;
        _settings.IsPrimaryMuted = muted;

        PrimaryVolumeSlider.Value = Math.Round(master * 100.0);
        PrimaryVolumePercentText.Text = $"{(int)PrimaryVolumeSlider.Value}%";
        PrimaryLeftSlider.Value = Math.Round(left * 100.0);
        PrimaryLeftText.Text = $"{(int)PrimaryLeftSlider.Value}%";
        PrimaryRightSlider.Value = Math.Round(right * 100.0);
        PrimaryRightText.Text = $"{(int)PrimaryRightSlider.Value}%";
        UpdateMuteButtonsText();
    }

    private void ApplyPrimaryVolumeToEndpoint()
    {
        if (PrimaryDeviceCombo.SelectedItem is not AudioDeviceInfo primary) return;
        _deviceWatcher.SetEndpointVolume(
            primary.Id,
            _settings.PrimaryVolume,
            _settings.PrimaryLeftVolume,
            _settings.PrimaryRightVolume,
            _settings.IsPrimaryMuted);
    }

    private void UpdateDeviceFormatBadges()
    {
        var p = PrimaryDeviceCombo.SelectedItem as AudioDeviceInfo;
        var s = SecondaryDeviceCombo.SelectedItem as AudioDeviceInfo;
        PrimaryFormatText.Text = p?.FormatBadge ?? string.Empty;
        SecondaryFormatText.Text = s?.FormatBadge ?? string.Empty;
    }

    private void OnDevicesChanged()
    {
        Dispatcher.Invoke(() =>
        {
            RefreshDeviceList();

            if (_wantsMirroring && _settings.AutoReconnect && !_mirrorService.IsRunning)
            {
                TryStartMirroring(silentIfMissing: true);
            }
        });
    }

    private void OnMirrorStateChanged(bool isRunning, string? errorReason)
    {
        Dispatcher.Invoke(() => UpdateStatusUi(errorReason));
    }

    private void UpdateStatusUi(string? errorReason = null)
    {
        bool he = _settings.Language == "he";
        bool running = _mirrorService.IsRunning;

        if (running)
        {
            StatusDot.Fill = new SolidColorBrush(MediaColor.FromRgb(52, 211, 153));
            StatusTitleText.Text = he ? "שידור כפול פעיל" : "Mirroring Active";
            var p = PrimaryDeviceCombo.SelectedItem as AudioDeviceInfo;
            var s = SecondaryDeviceCombo.SelectedItem as AudioDeviceInfo;
            StatusDetailText.Text = $"{p?.FriendlyName}  ➔  {s?.FriendlyName}";
            ToggleMirrorButton.Content = he ? "⏹  עצור שידור" : "⏹  Stop Mirroring";
            ToggleMirrorButton.Background = new SolidColorBrush(MediaColor.FromRgb(225, 29, 72));
            if (_trayToggleItem is not null) _trayToggleItem.Text = "Stop Mirroring";
        }
        else
        {
            StatusDot.Fill = new SolidColorBrush(
                string.IsNullOrEmpty(errorReason)
                    ? MediaColor.FromRgb(100, 116, 139)
                    : MediaColor.FromRgb(245, 158, 11));

            if (!string.IsNullOrEmpty(errorReason))
            {
                StatusTitleText.Text = he ? "ממתין לחיבור מחדש..." : "Waiting to Reconnect...";
                StatusDetailText.Text = errorReason;
            }
            else if (_devices.Count < 2)
            {
                StatusTitleText.Text = he ? "חבר זוג אוזניות נוסף" : "Connect a 2nd Pair of Headphones";
                StatusDetailText.Text = he
                    ? $"זוהו {_devices.Count} התקני שמע פעילים"
                    : $"{_devices.Count} active playback device(s) detected";
            }
            else
            {
                StatusTitleText.Text = he ? "מוכן לשידור" : "Ready";
                StatusDetailText.Text = he
                    ? "בחר 2 אוזניות ולחץ על הפעל שידור"
                    : "Select two headphones and press Start Mirroring";
            }

            ToggleMirrorButton.Content = he ? "▶  הפעל שידור כפול" : "▶  Start Mirroring";
            ToggleMirrorButton.Background = new SolidColorBrush(MediaColor.FromRgb(14, 165, 233));
            if (_trayToggleItem is not null) _trayToggleItem.Text = "Start Mirroring";
        }
    }

    private void ToggleMirroring()
    {
        if (_mirrorService.IsRunning)
        {
            _wantsMirroring = false;
            _mirrorService.Stop();
        }
        else
        {
            TryStartMirroring(silentIfMissing: false);
        }
    }

    private void TryStartMirroring(bool silentIfMissing)
    {
        var primary = PrimaryDeviceCombo.SelectedItem as AudioDeviceInfo;
        var secondary = SecondaryDeviceCombo.SelectedItem as AudioDeviceInfo;

        if (primary is null || secondary is null || primary.Id == secondary.Id)
        {
            if (!silentIfMissing)
            {
                bool he = _settings.Language == "he";
                System.Windows.MessageBox.Show(
                    he
                        ? "יש לבחור שני התקני שמע שונים (אוזניות 1 ואוזניות 2)."
                        : "Please select two different audio devices (Headphones 1 and Headphones 2).",
                    "TwinAudio",
                    MessageBoxButton.OK,
                    MessageBoxImage.Warning);
            }
            return;
        }

        try
        {
            _wantsMirroring = true;
            _mirrorService.LatencyMs = _settings.BufferLatencyMs;
            _mirrorService.Start(primary.Id, secondary.Id);

            _settings.PrimaryDeviceId = primary.Id;
            _settings.SecondaryDeviceId = secondary.Id;
            _settingsService.Save(_settings);
        }
        catch (Exception ex)
        {
            if (!silentIfMissing)
            {
                System.Windows.MessageBox.Show(
                    $"Could not start audio mirroring:\n{ex.Message}",
                    "TwinAudio",
                    MessageBoxButton.OK,
                    MessageBoxImage.Error);
            }
            UpdateStatusUi(ex.Message);
        }
    }

    private void MeterTimer_Tick(object? sender, EventArgs e)
    {
        const double maxWidth = 120.0;
        double inPeak = _mirrorService.IsRunning ? _mirrorService.InputPeak : 0.0;
        double outPeak = _mirrorService.IsRunning ? _mirrorService.OutputPeak : 0.0;

        InputMeterBar.Width = Math.Clamp(inPeak * maxWidth, 0, maxWidth);
        OutputMeterBar.Width = Math.Clamp(outPeak * maxWidth, 0, maxWidth);
    }

    private void ToggleMirrorButton_Click(object sender, RoutedEventArgs e) => ToggleMirroring();

    private void RefreshDevicesButton_Click(object sender, RoutedEventArgs e) => RefreshDeviceList();

    private void SwapButton_Click(object sender, RoutedEventArgs e)
    {
        var p = PrimaryDeviceCombo.SelectedItem as AudioDeviceInfo;
        var s = SecondaryDeviceCombo.SelectedItem as AudioDeviceInfo;
        if (p is null || s is null) return;

        bool wasRunning = _mirrorService.IsRunning;
        if (wasRunning) _mirrorService.Stop();

        _isInitializing = true;
        PrimaryDeviceCombo.SelectedItem = s;
        SecondaryDeviceCombo.SelectedItem = p;
        SyncPrimarySlidersFromEndpoint(s);
        _isInitializing = false;

        _settings.PrimaryDeviceId = s.Id;
        _settings.SecondaryDeviceId = p.Id;
        _settingsService.Save(_settings);
        UpdateDeviceFormatBadges();

        if (wasRunning) TryStartMirroring(silentIfMissing: true);
    }

    private void DeviceCombo_SelectionChanged(object sender, System.Windows.Controls.SelectionChangedEventArgs e)
    {
        if (_isInitializing) return;

        var p = PrimaryDeviceCombo.SelectedItem as AudioDeviceInfo;
        var s = SecondaryDeviceCombo.SelectedItem as AudioDeviceInfo;

        if (ReferenceEquals(sender, PrimaryDeviceCombo))
        {
            _isInitializing = true;
            SyncPrimarySlidersFromEndpoint(p);
            _isInitializing = false;
        }

        _settings.PrimaryDeviceId = p?.Id;
        _settings.SecondaryDeviceId = s?.Id;
        _settingsService.Save(_settings);
        UpdateDeviceFormatBadges();

        if (_mirrorService.IsRunning && p is not null && s is not null && p.Id != s.Id)
        {
            TryStartMirroring(silentIfMissing: true);
        }
    }

    private void PrimaryVolumeSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_isInitializing) return;
        float vol = (float)(e.NewValue / 100.0);
        _settings.PrimaryVolume = vol;
        PrimaryVolumePercentText.Text = $"{(int)e.NewValue}%";
        ApplyPrimaryVolumeToEndpoint();
        _settingsService.Save(_settings);
    }

    private void PrimaryChannelSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_isInitializing) return;
        _settings.PrimaryLeftVolume = (float)(PrimaryLeftSlider.Value / 100.0);
        _settings.PrimaryRightVolume = (float)(PrimaryRightSlider.Value / 100.0);
        PrimaryLeftText.Text = $"{(int)PrimaryLeftSlider.Value}%";
        PrimaryRightText.Text = $"{(int)PrimaryRightSlider.Value}%";
        ApplyPrimaryVolumeToEndpoint();
        _settingsService.Save(_settings);
    }

    private void PrimaryMuteButton_Click(object sender, RoutedEventArgs e)
    {
        _settings.IsPrimaryMuted = !_settings.IsPrimaryMuted;
        ApplyPrimaryVolumeToEndpoint();
        _settingsService.Save(_settings);
        UpdateMuteButtonsText();
    }

    private void VolumeSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_isInitializing) return;
        float vol = (float)(e.NewValue / 100.0);
        _mirrorService.Volume = vol;
        VolumePercentText.Text = $"{(int)e.NewValue}%";
        _settings.SecondaryVolume = vol;
        _settingsService.Save(_settings);
    }

    private void SecondaryChannelSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_isInitializing) return;
        float left = (float)(SecondaryLeftSlider.Value / 100.0);
        float right = (float)(SecondaryRightSlider.Value / 100.0);
        _mirrorService.LeftVolume = left;
        _mirrorService.RightVolume = right;
        _settings.SecondaryLeftVolume = left;
        _settings.SecondaryRightVolume = right;
        SecondaryLeftText.Text = $"{(int)SecondaryLeftSlider.Value}%";
        SecondaryRightText.Text = $"{(int)SecondaryRightSlider.Value}%";
        _settingsService.Save(_settings);
    }

    private void MuteButton_Click(object sender, RoutedEventArgs e)
    {
        _settings.IsSecondaryMuted = !_settings.IsSecondaryMuted;
        _mirrorService.IsMuted = _settings.IsSecondaryMuted;
        _settingsService.Save(_settings);
        UpdateMuteButtonsText();
    }

    private void UpdateMuteButtonsText()
    {
        bool he = _settings.Language == "he";

        if (_settings.IsPrimaryMuted)
        {
            PrimaryMuteButton.Content = he ? "🔇 מושתק" : "🔇 Muted";
            PrimaryMuteButton.Background = new SolidColorBrush(MediaColor.FromRgb(127, 29, 29));
        }
        else
        {
            PrimaryMuteButton.Content = he ? "🔊 השתק" : "🔊 Mute";
            PrimaryMuteButton.Background = new SolidColorBrush(MediaColor.FromRgb(30, 41, 59));
        }

        if (_settings.IsSecondaryMuted)
        {
            MuteButton.Content = he ? "🔇 מושתק" : "🔇 Muted";
            MuteButton.Background = new SolidColorBrush(MediaColor.FromRgb(127, 29, 29));
        }
        else
        {
            MuteButton.Content = he ? "🔊 השתק" : "🔊 Mute";
            MuteButton.Background = new SolidColorBrush(MediaColor.FromRgb(30, 41, 59));
        }
    }

    private void LatencySlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_isInitializing) return;
        int ms = (int)e.NewValue;
        LatencyValueText.Text = $"{ms} ms";
        _settings.BufferLatencyMs = ms;
        _mirrorService.LatencyMs = ms;
        _settingsService.Save(_settings);
    }

    private void SettingsCheck_Changed(object sender, RoutedEventArgs e)
    {
        if (_isInitializing) return;
        _settings.AutoMirrorOnStart = AutoStartCheck.IsChecked == true;
        _settings.AutoReconnect = AutoReconnectCheck.IsChecked == true;
        _settings.MinimizeToTray = MinimizeTrayCheck.IsChecked == true;
        _settings.CheckUpdatesOnStart = CheckUpdatesCheck.IsChecked == true;
        _settingsService.Save(_settings);
    }

    private void LangToggleButton_Click(object sender, RoutedEventArgs e)
    {
        _settings.Language = _settings.Language == "he" ? "en" : "he";
        _settingsService.Save(_settings);
        ApplyLocalization();
    }

    private void ApplyLocalization()
    {
        bool he = _settings.Language == "he";
        RootGrid.FlowDirection = he ? System.Windows.FlowDirection.RightToLeft : System.Windows.FlowDirection.LeftToRight;

        LangToggleButton.Content = he ? "English" : "עברית";
        CheckUpdateButton.Content = he ? "עדכונים" : "Updates";
        SubtitleText.Text = he
            ? "שידור שמע זהה לאוזניות USB ובלוטוס בו-זמנית"
            : "Mirror audio to two USB or Bluetooth headphones";

        PrimaryHeaderText.Text = he ? "🎧  אוזניות 1 (מקור ראשי)" : "🎧  Headphones 1 (Primary Source)";
        SecondaryHeaderText.Text = he ? "🎧  אוזניות 2 (שידור מקביל)" : "🎧  Headphones 2 (Mirrored Output)";
        SwapButtonText.Text = he ? "⇅  החלף בין האוזניות" : "⇅  Swap Headphones";
        PrimaryVolumeLabelText.Text = he ? "עוצמה" : "Volume";
        VolumeLabelText.Text = he ? "עוצמה" : "Volume";
        LatencyLabelText.Text = he ? "באפר סנכרון" : "Sync Buffer";

        AutoStartCheck.Content = he ? "הפעל אוטומטית בהפעלה" : "Auto-start mirroring";
        AutoReconnectCheck.Content = he ? "חיבור מחדש אוטומטי" : "Auto-reconnect devices";
        MinimizeTrayCheck.Content = he ? "מזער למגש המערכת" : "Minimize to system tray";
        CheckUpdatesCheck.Content = he ? "בדוק עדכונים בהפעלה" : "Check updates on startup";

        UpdateMuteButtonsText();
        UpdateStatusUi();
    }

    private async void CheckUpdateButton_Click(object sender, RoutedEventArgs e)
    {
        await CheckUpdatesAsync(silentIfUpToDate: false);
    }

    private async Task CheckUpdatesAsync(bool silentIfUpToDate)
    {
        bool he = _settings.Language == "he";
        CheckUpdateButton.IsEnabled = false;
        CheckUpdateButton.Content = he ? "בודק..." : "Checking...";

        var (available, release, error) = await _updateService.CheckForUpdatesAsync();

        CheckUpdateButton.IsEnabled = true;
        CheckUpdateButton.Content = he ? "עדכונים" : "Updates";

        if (available && release is not null)
        {
            _availableRelease = release;
            UpdateTitleText.Text = he
                ? $"גרסה חדשה זמינה: {release.TagName}"
                : $"New version available: {release.TagName}";
            InstallUpdateButton.Content = he ? "התקן עדכון" : "Install";
            ViewReleaseButton.Content = "GitHub";
            UpdateBanner.Visibility = Visibility.Visible;
        }
        else if (!silentIfUpToDate)
        {
            if (!string.IsNullOrEmpty(error))
            {
                System.Windows.MessageBox.Show(
                    he ? $"בדיקת העדכונים נכשלה:\n{error}" : $"Update check failed:\n{error}",
                    "TwinAudio",
                    MessageBoxButton.OK,
                    MessageBoxImage.Warning);
            }
            else
            {
                System.Windows.MessageBox.Show(
                    he
                        ? $"התוכנה מעודכנת לגרסה האחרונה ({UpdateService.CurrentVersionString})."
                        : $"You are running the latest version ({UpdateService.CurrentVersionString}).",
                    "TwinAudio",
                    MessageBoxButton.OK,
                    MessageBoxImage.Information);
            }
        }
    }

    private async void InstallUpdateButton_Click(object sender, RoutedEventArgs e)
    {
        if (_availableRelease is null) return;

        InstallUpdateButton.IsEnabled = false;
        UpdateProgressBar.Visibility = Visibility.Visible;
        UpdateProgressBar.Value = 0;

        var progress = new Progress<double>(pct => UpdateProgressBar.Value = pct);

        try
        {
            await _updateService.DownloadAndRunInstallerAsync(_availableRelease, progress);
            ExitApplication();
        }
        catch (Exception ex)
        {
            InstallUpdateButton.IsEnabled = true;
            UpdateProgressBar.Visibility = Visibility.Collapsed;
            System.Windows.MessageBox.Show(
                $"Update failed: {ex.Message}",
                "TwinAudio",
                MessageBoxButton.OK,
                MessageBoxImage.Error);
        }
    }

    private void ViewReleaseButton_Click(object sender, RoutedEventArgs e)
    {
        var url = _availableRelease?.HtmlUrl
                  ?? $"https://github.com/{UpdateService.RepoOwner}/{UpdateService.RepoName}/releases";
        Process.Start(new ProcessStartInfo(url) { UseShellExecute = true });
    }

    private void Window_Closing(object sender, CancelEventArgs e)
    {
        if (!_isClosingForExit && _settings.MinimizeToTray)
        {
            e.Cancel = true;
            Hide();
            return;
        }

        if (!_isClosingForExit)
        {
            ExitApplication();
        }
    }
}
