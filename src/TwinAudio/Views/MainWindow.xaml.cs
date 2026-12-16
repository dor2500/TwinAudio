using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.IO.Compression;
using System.Net.Http;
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
    private ReleaseInfo? _availableRelease;
    private Forms.NotifyIcon? _trayIcon;
    private Forms.ToolStripMenuItem? _trayToggleItem;
    private bool _isInitializing = true;
    private bool _isClosingForExit;
    private bool _wantsMirroring;
    private string? _previousDefaultDeviceId;

    public ObservableCollection<AudioDeviceInfo> AvailableDevices { get; } = [];
    public ObservableCollection<MirrorTargetViewModel> Targets { get; } = [];

    public MainWindow()
    {
        InitializeComponent();
        DataContext = this;

        _settings = _settingsService.Load();
        App.ApplyTheme(_settings.Theme == "light");
        VersionText.Text = UpdateService.CurrentVersionString;

        _meterTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(45) };
        _meterTimer.Tick += MeterTimer_Tick;

        _deviceWatcher.DevicesChanged += OnDevicesChanged;
        _mirrorService.StateChanged += OnMirrorStateChanged;

        OutputsItemsControl.ItemsSource = Targets;

        SetupTrayIcon();
        ApplySettingsToUi();
        RefreshDeviceList();
        ApplyLocalization();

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
            Text = "TwinAudio — Multi-Device Audio Mirror",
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
        RestoreDefaultPlaybackDeviceIfNeeded();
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

        LatencySlider.Value = Math.Clamp(_settings.BufferLatencyMs, 10, 300);
        LatencyValueText.Text = $"{(int)LatencySlider.Value} ms";
        _mirrorService.LatencyMs = (int)LatencySlider.Value;

        AutoStartCheck.IsChecked = _settings.AutoMirrorOnStart;
        AutoReconnectCheck.IsChecked = _settings.AutoReconnect;
        AutoSwitchDefaultCheck.IsChecked = _settings.AutoSwitchDefaultDevice;
        MinimizeTrayCheck.IsChecked = _settings.MinimizeToTray;
        CheckUpdatesCheck.IsChecked = _settings.CheckUpdatesOnStart;

        UpdatePrimaryMuteButtonText();
    }

    private void RefreshDeviceList()
    {
        var prevPrimaryId = (PrimaryDeviceCombo.SelectedItem as AudioDeviceInfo)?.Id ?? _settings.PrimaryDeviceId;
        var devices = _deviceWatcher.GetPlaybackDevices();

        _isInitializing = true;

        AvailableDevices.Clear();
        foreach (var d in devices)
        {
            AvailableDevices.Add(d);
        }

        PrimaryDeviceCombo.ItemsSource = AvailableDevices;
        var primaryMatch = devices.FirstOrDefault(d => d.Id == prevPrimaryId)
                           ?? devices.FirstOrDefault(d => d.IsVirtual)
                           ?? devices.FirstOrDefault(d => d.IsDefault)
                           ?? devices.FirstOrDefault();

        PrimaryDeviceCombo.SelectedItem = primaryMatch;
        SyncPrimarySlidersFromEndpoint(primaryMatch);

        // Rebuild or reconcile targets
        if (Targets.Count == 0)
        {
            LoadTargetsFromSettings(devices, primaryMatch?.Id);
        }
        else
        {
            foreach (var target in Targets)
            {
                var prevId = target.SelectedDevice?.Id;
                target.SelectedDevice = devices.FirstOrDefault(d => d.Id == prevId)
                                        ?? devices.FirstOrDefault(d => d.Id != primaryMatch?.Id);
            }
        }

        _isInitializing = false;

        UpdatePrimaryFormatBadge();
        UpdateVirtualOutputButton();
        UpdateOutputsHeader();
        UpdateStatusUi();
    }

    private void LoadTargetsFromSettings(IReadOnlyList<AudioDeviceInfo> devices, string? primaryId)
    {
        bool he = _settings.Language == "he";
        Targets.Clear();

        if (_settings.Targets.Count > 0)
        {
            foreach (var cfg in _settings.Targets)
            {
                var dev = devices.FirstOrDefault(d => d.Id == cfg.DeviceId);
                if (dev is null) continue;

                Targets.Add(new MirrorTargetViewModel
                {
                    Index = Targets.Count + 1,
                    IsHebrew = he,
                    SelectedDevice = dev,
                    VolumePercent = cfg.Volume * 100.0,
                    LeftPercent = cfg.LeftVolume * 100.0,
                    RightPercent = cfg.RightVolume * 100.0,
                    IsMuted = cfg.IsMuted
                });
            }
        }

        // Backward-compatible migration from v1.0/v1.1 SecondaryDeviceId or first-time default
        if (Targets.Count == 0)
        {
            var fallback = devices.FirstOrDefault(d => d.Id == _settings.SecondaryDeviceId && d.Id != primaryId)
                           ?? devices.FirstOrDefault(d => (d.IsUsb || d.IsBluetooth) && d.Id != primaryId)
                           ?? devices.FirstOrDefault(d => d.Id != primaryId);

            if (fallback is not null)
            {
                Targets.Add(new MirrorTargetViewModel
                {
                    Index = 1,
                    IsHebrew = he,
                    SelectedDevice = fallback,
                    VolumePercent = _settings.SecondaryVolume * 100.0,
                    LeftPercent = _settings.SecondaryLeftVolume * 100.0,
                    RightPercent = _settings.SecondaryRightVolume * 100.0,
                    IsMuted = _settings.IsSecondaryMuted
                });
            }
        }
    }

    private void SaveTargetsToSettings()
    {
        _settings.Targets = Targets
            .Where(t => t.SelectedDevice is not null)
            .Select(t => t.ToConfig())
            .ToList();
        _settingsService.Save(_settings);
    }

    private void ReindexTargets()
    {
        bool he = _settings.Language == "he";
        for (int i = 0; i < Targets.Count; i++)
        {
            Targets[i].Index = i + 1;
            Targets[i].IsHebrew = he;
        }
        UpdateOutputsHeader();
    }

    private void UpdateOutputsHeader()
    {
        bool he = _settings.Language == "he";
        OutputsHeaderText.Text = he
            ? $"התקני פלט מקבילים ({Targets.Count})"
            : $"Mirrored Outputs ({Targets.Count})";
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
        UpdatePrimaryMuteButtonText();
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

    private void UpdatePrimaryFormatBadge()
    {
        var p = PrimaryDeviceCombo.SelectedItem as AudioDeviceInfo;
        PrimaryFormatText.Text = p?.FormatBadge ?? string.Empty;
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
        int activeCount = _mirrorService.ActiveOutputCount;

        ActiveOutputsBadge.Text = he
            ? $"{activeCount} פלטים פעילים"
            : $"{activeCount} output(s) active";

        if (running)
        {
            StatusDot.Fill = new SolidColorBrush(MediaColor.FromRgb(52, 211, 153));
            StatusTitleText.Text = he ? $"שידור פעיל ({activeCount} התקנים)" : $"Mirroring Active ({activeCount} devices)";
            var p = PrimaryDeviceCombo.SelectedItem as AudioDeviceInfo;
            StatusDetailText.Text = he
                ? $"מקור: {p?.FriendlyName} ➔ {activeCount} התקני פלט"
                : $"Source: {p?.FriendlyName} ➔ {activeCount} output(s)";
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
            else if (AvailableDevices.Count < 2)
            {
                StatusTitleText.Text = he ? "חבר התקן שמע נוסף" : "Connect Additional Audio Devices";
                StatusDetailText.Text = he
                    ? $"זוהו {AvailableDevices.Count} התקני שמע פעילים"
                    : $"{AvailableDevices.Count} active playback device(s) detected";
            }
            else
            {
                StatusTitleText.Text = he ? "מוכן לשידור" : "Ready";
                StatusDetailText.Text = he
                    ? "בחר מקור ראשי והתקני פלט ולחץ על הפעל שידור"
                    : "Select source and output devices, then press Start Mirroring";
            }

            ToggleMirrorButton.Content = he ? "▶  הפעל שידור" : "▶  Start Mirroring";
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
            RestoreDefaultPlaybackDeviceIfNeeded();
        }
        else
        {
            TryStartMirroring(silentIfMissing: false);
        }
    }

    private void TryStartMirroring(bool silentIfMissing)
    {
        var primary = PrimaryDeviceCombo.SelectedItem as AudioDeviceInfo;
        var validTargets = Targets
            .Where(t => t.SelectedDevice is not null && t.SelectedDevice.Id != primary?.Id)
            .Select(t => t.ToConfig())
            .ToList();

        if (primary is null || validTargets.Count == 0)
        {
            if (!silentIfMissing)
            {
                bool he = _settings.Language == "he";
                System.Windows.MessageBox.Show(
                    he
                        ? "יש לבחור התקן מקור ולפחות התקן פלט אחד שונה ממנו."
                        : "Please select a primary source and at least one different output device.",
                    "TwinAudio",
                    MessageBoxButton.OK,
                    MessageBoxImage.Warning);
            }
            return;
        }

        try
        {
            _wantsMirroring = true;
            if (_settings.AutoSwitchDefaultDevice)
            {
                var currentDefault = _deviceWatcher.GetDefaultPlaybackDeviceId();
                if (!string.IsNullOrEmpty(currentDefault) && currentDefault != primary.Id)
                {
                    _previousDefaultDeviceId ??= currentDefault;
                    PolicyConfigService.SetDefaultPlaybackDevice(primary.Id);
                }
            }

            _mirrorService.LatencyMs = _settings.BufferLatencyMs;
            _mirrorService.Start(primary.Id, validTargets);

            _settings.PrimaryDeviceId = primary.Id;
            SaveTargetsToSettings();
            UpdateStatusUi();

            if (!silentIfMissing && _mirrorService.LastFailedOutputs.Count > 0)
            {
                bool he = _settings.Language == "he";
                var failedNames = _mirrorService.LastFailedOutputs
                    .Select(f =>
                    {
                        var name = AvailableDevices.FirstOrDefault(d => d.Id == f.DeviceId)?.FriendlyName ?? f.DeviceId;
                        return $"• {name}: {f.Reason}";
                    });
                var msg = string.Join("\n", failedNames);
                System.Windows.MessageBox.Show(
                    he
                        ? $"חלק מהתקני הפלט לא הצליחו להתחיל:\n{msg}"
                        : $"Some output devices could not start:\n{msg}",
                    "TwinAudio",
                    MessageBoxButton.OK,
                    MessageBoxImage.Warning);
            }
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
        double inPeak = _mirrorService.IsRunning ? _mirrorService.InputPeak : 0.0;
        InputMeterBar.Width = Math.Clamp(inPeak * 114.0, 0, 114.0);

        foreach (var target in Targets)
        {
            double peak = _mirrorService.IsRunning && target.SelectedDevice is not null
                ? _mirrorService.GetTargetPeak(target.SelectedDevice.Id)
                : 0.0;
            target.MeterWidth = Math.Clamp(peak * 66.0, 0, 66.0);
        }
    }

    private void ToggleMirrorButton_Click(object sender, RoutedEventArgs e) => ToggleMirroring();

    private void RefreshDevicesButton_Click(object sender, RoutedEventArgs e) => RefreshDeviceList();

    private void AddOutputButton_Click(object sender, RoutedEventArgs e)
    {
        var primaryId = (PrimaryDeviceCombo.SelectedItem as AudioDeviceInfo)?.Id;
        var usedIds = Targets.Select(t => t.SelectedDevice?.Id).Where(id => id is not null).ToHashSet();

        var nextDevice = AvailableDevices.FirstOrDefault(d => d.Id != primaryId && !usedIds.Contains(d.Id))
                         ?? AvailableDevices.FirstOrDefault(d => d.Id != primaryId);

        if (nextDevice is null) return;

        Targets.Add(new MirrorTargetViewModel
        {
            Index = Targets.Count + 1,
            IsHebrew = _settings.Language == "he",
            SelectedDevice = nextDevice
        });

        ReindexTargets();
        SaveTargetsToSettings();

        if (_mirrorService.IsRunning)
        {
            TryStartMirroring(silentIfMissing: true);
        }
    }

    private void AddAllOutputsButton_Click(object sender, RoutedEventArgs e)
    {
        var primaryId = (PrimaryDeviceCombo.SelectedItem as AudioDeviceInfo)?.Id;
        var usedIds = Targets.Select(t => t.SelectedDevice?.Id).Where(id => id is not null).ToHashSet();

        bool addedAny = false;
        foreach (var device in AvailableDevices)
        {
            if (device.Id == primaryId || usedIds.Contains(device.Id)) continue;

            Targets.Add(new MirrorTargetViewModel
            {
                Index = Targets.Count + 1,
                IsHebrew = _settings.Language == "he",
                SelectedDevice = device
            });
            usedIds.Add(device.Id);
            addedAny = true;
        }

        if (!addedAny) return;

        ReindexTargets();
        SaveTargetsToSettings();

        if (_mirrorService.IsRunning)
        {
            TryStartMirroring(silentIfMissing: true);
        }
    }

    private void RemoveOutputButton_Click(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement { Tag: MirrorTargetViewModel vm })
        {
            Targets.Remove(vm);
            ReindexTargets();
            SaveTargetsToSettings();

            if (_mirrorService.IsRunning)
            {
                if (Targets.Count == 0)
                    _mirrorService.Stop();
                else
                    TryStartMirroring(silentIfMissing: true);
            }
        }
    }

    private void PrimaryDeviceCombo_SelectionChanged(object sender, System.Windows.Controls.SelectionChangedEventArgs e)
    {
        if (_isInitializing) return;

        var p = PrimaryDeviceCombo.SelectedItem as AudioDeviceInfo;
        _isInitializing = true;
        SyncPrimarySlidersFromEndpoint(p);
        _isInitializing = false;

        _settings.PrimaryDeviceId = p?.Id;
        _settingsService.Save(_settings);
        UpdatePrimaryFormatBadge();

        if (_mirrorService.IsRunning && p is not null)
        {
            TryStartMirroring(silentIfMissing: true);
        }
    }

    private void TargetDeviceCombo_SelectionChanged(object sender, System.Windows.Controls.SelectionChangedEventArgs e)
    {
        if (_isInitializing) return;
        SaveTargetsToSettings();

        if (_mirrorService.IsRunning)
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
        UpdatePrimaryMuteButtonText();
    }

    private void TargetVolumeSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_isInitializing) return;
        if (sender is FrameworkElement { DataContext: MirrorTargetViewModel vm } && vm.SelectedDevice is not null)
        {
            _mirrorService.UpdateTargetVolume(
                vm.SelectedDevice.Id,
                vm.VolumeScalar,
                vm.LeftScalar,
                vm.RightScalar,
                vm.IsMuted);
            SaveTargetsToSettings();
        }
    }

    private void TargetMuteButton_Click(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement { Tag: MirrorTargetViewModel vm })
        {
            vm.IsMuted = !vm.IsMuted;
            if (vm.SelectedDevice is not null)
            {
                _mirrorService.UpdateTargetVolume(
                    vm.SelectedDevice.Id,
                    vm.VolumeScalar,
                    vm.LeftScalar,
                    vm.RightScalar,
                    vm.IsMuted);
            }
            SaveTargetsToSettings();
        }
    }

    private void UpdatePrimaryMuteButtonText()
    {
        bool he = _settings.Language == "he";
        var res = System.Windows.Application.Current.Resources;
        if (_settings.IsPrimaryMuted)
        {
            PrimaryMuteButton.Content = he ? "🔇 מושתק" : "🔇 Muted";
            PrimaryMuteButton.Background = (System.Windows.Media.Brush)res["MuteActiveBgBrush"];
            PrimaryMuteButton.Foreground = (System.Windows.Media.Brush)res["MuteActiveFgBrush"];
        }
        else
        {
            PrimaryMuteButton.Content = he ? "🔊 השתק" : "🔊 Mute";
            PrimaryMuteButton.Background = (System.Windows.Media.Brush)res["SubtleBtnBgBrush"];
            PrimaryMuteButton.Foreground = (System.Windows.Media.Brush)res["TextPrimaryBrush"];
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
        _settings.AutoSwitchDefaultDevice = AutoSwitchDefaultCheck.IsChecked == true;
        _settings.MinimizeToTray = MinimizeTrayCheck.IsChecked == true;
        _settings.CheckUpdatesOnStart = CheckUpdatesCheck.IsChecked == true;
        _settingsService.Save(_settings);
    }

    private void ThemeToggleButton_Click(object sender, RoutedEventArgs e)
    {
        _settings.Theme = _settings.Theme == "light" ? "dark" : "light";
        _settingsService.Save(_settings);
        ApplyCurrentTheme();
    }

    private void ApplyCurrentTheme()
    {
        bool isLight = _settings.Theme == "light";
        App.ApplyTheme(isLight);
        UpdateThemeButtonText();
        UpdatePrimaryMuteButtonText();
        foreach (var target in Targets)
        {
            target.RefreshTheme();
        }
    }

    private void UpdateThemeButtonText()
    {
        bool he = _settings.Language == "he";
        bool isLight = _settings.Theme == "light";
        ThemeToggleButton.Content = isLight
            ? (he ? "🌙 כהה" : "🌙 Dark")
            : (he ? "☀️ בהיר" : "☀️ Light");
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
            ? "שידור שמע זהה ל-2, 3 או 10+ אוזניות ורמקולים בו-זמנית"
            : "Mirror audio to 2, 3, or 10+ USB & Bluetooth devices simultaneously";

        PrimaryHeaderText.Text = he ? "🎧  מקור ראשי (שמע מרכזי)" : "🎧  Primary Source (Main Output)";
        PrimaryVolumeLabelText.Text = he ? "עוצמה" : "Volume";
        AddOutputButton.Content = he ? "+ הוסף פלט" : "+ Add Output";
        AddAllOutputsButton.Content = he ? "+ הוסף הכל" : "+ Add All";
        LatencyLabelText.Text = he ? "באפר סנכרון" : "Sync Buffer";

        AutoStartCheck.Content = he ? "הפעל אוטומטית בהפעלה" : "Auto-start mirroring";
        AutoReconnectCheck.Content = he ? "חיבור מחדש אוטומטי" : "Auto-reconnect devices";
        AutoSwitchDefaultCheck.Content = he ? "החלף פלט Windows אוטומטית" : "Auto-switch Windows output";
        MinimizeTrayCheck.Content = he ? "מזער למגש המערכת" : "Minimize to system tray";
        CheckUpdatesCheck.Content = he ? "בדוק עדכונים בהפעלה" : "Check updates on startup";

        ReindexTargets();
        UpdateThemeButtonText();
        UpdateVirtualOutputButton();
        UpdatePrimaryMuteButtonText();
        UpdateStatusUi();
    }

    private void RestoreDefaultPlaybackDeviceIfNeeded()
    {
        if (!string.IsNullOrEmpty(_previousDefaultDeviceId))
        {
            PolicyConfigService.SetDefaultPlaybackDevice(_previousDefaultDeviceId);
            _previousDefaultDeviceId = null;
        }
    }

    private void UpdateVirtualOutputButton()
    {
        bool he = _settings.Language == "he";
        var virtualDevice = AvailableDevices.FirstOrDefault(d => d.IsVirtual);
        if (virtualDevice is not null)
        {
            bool namedTwinAudio = virtualDevice.FriendlyName.Contains("TwinAudio", StringComparison.OrdinalIgnoreCase);
            VirtualOutputButton.Content = namedTwinAudio
                ? (he ? "✓ פלט TwinAudio מוכן" : "✓ TwinAudio Ready")
                : (he ? "⚡ הגדר כ-TwinAudio" : "⚡ Rename to TwinAudio");
        }
        else
        {
            VirtualOutputButton.Content = he ? "⚡ התקן פלט TwinAudio" : "⚡ Setup Virtual Output";
        }
    }

    private async void VirtualOutputButton_Click(object sender, RoutedEventArgs e)
    {
        bool he = _settings.Language == "he";
        var virtualDevice = AvailableDevices.FirstOrDefault(d => d.IsVirtual);

        if (virtualDevice is null)
        {
            var res = System.Windows.MessageBox.Show(
                he
                    ? "כדי שיופיע התקן שמע בשם TwinAudio בתפריט הקול של Windows, TwinAudio תוריד ותתקין כעת את הדרייבר החינמי VB-Audio Virtual Cable (התקנה חד-פעמית, תדרוש אישור מנהל UAC).\n\nלהמשיך?"
                    : "To add a dedicated 'TwinAudio' output device to Windows Sound Settings, TwinAudio will now download and install the free VB-Audio Virtual Cable driver (one-time setup, requires UAC admin prompt).\n\nContinue?",
                "TwinAudio Virtual Output",
                MessageBoxButton.YesNo,
                MessageBoxImage.Information);

            if (res == MessageBoxResult.Yes)
            {
                await InstallAndConfigureVirtualCableAsync();
            }
            return;
        }

        // Select it as Primary Source
        PrimaryDeviceCombo.SelectedItem = virtualDevice;

        if (!virtualDevice.FriendlyName.Contains("TwinAudio", StringComparison.OrdinalIgnoreCase))
        {
            var res = System.Windows.MessageBox.Show(
                he
                    ? $"זוהה התקן וירטואלי: {virtualDevice.FriendlyName}\n\nהאם לשנות את שמו ב-Windows ל-'TwinAudio' (ידרוש אישור מנהל UAC)?"
                    : $"Detected virtual device: {virtualDevice.FriendlyName}\n\nRename it to 'TwinAudio' in Windows Sound Settings (requires UAC admin prompt)?",
                "TwinAudio",
                MessageBoxButton.YesNo,
                MessageBoxImage.Question);

            if (res == MessageBoxResult.Yes)
            {
                TryRenameEndpointToTwinAudio(virtualDevice.Id);
            }
        }
        else if (_settings.AutoSwitchDefaultDevice)
        {
            PolicyConfigService.SetDefaultPlaybackDevice(virtualDevice.Id);
        }
    }

    private async Task InstallAndConfigureVirtualCableAsync()
    {
        bool he = _settings.Language == "he";
        VirtualOutputButton.IsEnabled = false;
        VirtualOutputButton.Content = he ? "מתקין דרייבר..." : "Installing...";

        try
        {
            var tempDir = Path.Combine(Path.GetTempPath(), "TwinAudio-VBCable");
            if (Directory.Exists(tempDir)) Directory.Delete(tempDir, true);
            Directory.CreateDirectory(tempDir);

            var zipPath = Path.Combine(tempDir, "VBCABLE_Driver_Pack45.zip");
            using (var http = new HttpClient { Timeout = TimeSpan.FromMinutes(2) })
            {
                var bytes = await http.GetByteArrayAsync("https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack45.zip");
                await File.WriteAllBytesAsync(zipPath, bytes);
            }

            ZipFile.ExtractToDirectory(zipPath, tempDir, overwriteFiles: true);
            var setupExe = Path.Combine(tempDir, "VBCABLE_Setup_x64.exe");
            if (!File.Exists(setupExe))
            {
                throw new FileNotFoundException("VBCABLE_Setup_x64.exe not found in driver archive.");
            }

            var proc = Process.Start(new ProcessStartInfo
            {
                FileName = setupExe,
                WorkingDirectory = tempDir,
                Verb = "runas",
                UseShellExecute = true
            });

            if (proc is not null)
            {
                await proc.WaitForExitAsync();
            }

            await Task.Delay(1500);
            RefreshDeviceList();

            var virtualDevice = AvailableDevices.FirstOrDefault(d => d.IsVirtual);
            if (virtualDevice is not null)
            {
                TryRenameEndpointToTwinAudio(virtualDevice.Id);
                RefreshDeviceList();
                var renamed = AvailableDevices.FirstOrDefault(d => d.IsVirtual);
                if (renamed is not null)
                {
                    PrimaryDeviceCombo.SelectedItem = renamed;
                }
            }
            else
            {
                System.Windows.MessageBox.Show(
                    he
                        ? "התקנת הדרייבר הסתיימה. אם ההתקן עדיין לא מופיע, בצע הפעלה מחדש למחשב ולחץ שוב על רענן."
                        : "Driver installation finished. If the virtual device does not appear yet, restart your PC and click Refresh.",
                    "TwinAudio",
                    MessageBoxButton.OK,
                    MessageBoxImage.Information);
            }
        }
        catch (Exception ex)
        {
            System.Windows.MessageBox.Show(
                he ? $"התקנת הדרייבר נכשלה:\n{ex.Message}" : $"Virtual driver installation failed:\n{ex.Message}",
                "TwinAudio",
                MessageBoxButton.OK,
                MessageBoxImage.Error);
        }
        finally
        {
            VirtualOutputButton.IsEnabled = true;
            UpdateVirtualOutputButton();
        }
    }

    private void TryRenameEndpointToTwinAudio(string deviceId)
    {
        try
        {
            // Endpoint ID format: {0.0.0.00000000}.{GUID}
            int idx = deviceId.LastIndexOf('{');
            if (idx < 0) return;
            string guid = deviceId[idx..];
            string regPath = $@"HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\{guid}\Properties";
            string psCommand =
                $"Set-ItemProperty -Path '{regPath}' -Name '{{a45c254e-df1c-4efd-8020-67d146a850e0}},2' -Value 'TwinAudio'; " +
                $"Set-ItemProperty -Path '{regPath}' -Name '{{b3f8fa53-0004-438e-9003-51a46e139bfc}},6' -Value 'TwinAudio'";

            var proc = Process.Start(new ProcessStartInfo
            {
                FileName = "powershell.exe",
                Arguments = $"-NoProfile -ExecutionPolicy Bypass -Command \"{psCommand}\"",
                Verb = "runas",
                UseShellExecute = true,
                WindowStyle = ProcessWindowStyle.Hidden
            });
            proc?.WaitForExit(5000);
            RefreshDeviceList();
        }
        catch
        {
            // User cancelled UAC or registry rename failed
        }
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
