using System.ComponentModel;
using System.Runtime.CompilerServices;
using System.Windows.Media;
using MediaBrush = System.Windows.Media.Brush;
using MediaColor = System.Windows.Media.Color;

namespace TwinAudio.Models;

public sealed class MirrorTargetViewModel : INotifyPropertyChanged
{
    private static readonly MediaBrush NormalMuteBg = new SolidColorBrush(MediaColor.FromRgb(30, 41, 59));
    private static readonly MediaBrush ActiveMuteBg = new SolidColorBrush(MediaColor.FromRgb(127, 29, 29));

    private AudioDeviceInfo? _selectedDevice;
    private float _volume = 1.0f;
    private float _leftVolume = 1.0f;
    private float _rightVolume = 1.0f;
    private bool _isMuted;
    private double _meterWidth;
    private int _index;
    private bool _isHebrew;

    public event PropertyChangedEventHandler? PropertyChanged;

    public int Index
    {
        get => _index;
        set
        {
            if (_index == value) return;
            _index = value;
            OnPropertyChanged();
            OnPropertyChanged(nameof(TitleText));
        }
    }

    public bool IsHebrew
    {
        get => _isHebrew;
        set
        {
            if (_isHebrew == value) return;
            _isHebrew = value;
            OnPropertyChanged();
            OnPropertyChanged(nameof(TitleText));
            OnPropertyChanged(nameof(VolumeLabel));
            OnPropertyChanged(nameof(MuteText));
        }
    }

    public AudioDeviceInfo? SelectedDevice
    {
        get => _selectedDevice;
        set
        {
            if (ReferenceEquals(_selectedDevice, value)) return;
            _selectedDevice = value;
            OnPropertyChanged();
            OnPropertyChanged(nameof(FormatBadge));
        }
    }

    public double VolumePercent
    {
        get => Math.Round(_volume * 100.0);
        set
        {
            float next = Math.Clamp((float)(value / 100.0), 0f, 1.5f);
            if (Math.Abs(_volume - next) < 0.001f) return;
            _volume = next;
            OnPropertyChanged();
            OnPropertyChanged(nameof(VolumePercentText));
        }
    }

    public double LeftPercent
    {
        get => Math.Round(_leftVolume * 100.0);
        set
        {
            float next = Math.Clamp((float)(value / 100.0), 0f, 1.0f);
            if (Math.Abs(_leftVolume - next) < 0.001f) return;
            _leftVolume = next;
            OnPropertyChanged();
            OnPropertyChanged(nameof(LeftPercentText));
        }
    }

    public double RightPercent
    {
        get => Math.Round(_rightVolume * 100.0);
        set
        {
            float next = Math.Clamp((float)(value / 100.0), 0f, 1.0f);
            if (Math.Abs(_rightVolume - next) < 0.001f) return;
            _rightVolume = next;
            OnPropertyChanged();
            OnPropertyChanged(nameof(RightPercentText));
        }
    }

    public bool IsMuted
    {
        get => _isMuted;
        set
        {
            if (_isMuted == value) return;
            _isMuted = value;
            OnPropertyChanged();
            OnPropertyChanged(nameof(MuteText));
            OnPropertyChanged(nameof(MuteBackground));
            OnPropertyChanged(nameof(MuteForeground));
        }
    }

    public double MeterWidth
    {
        get => _meterWidth;
        set
        {
            if (Math.Abs(_meterWidth - value) < 0.3) return;
            _meterWidth = value;
            OnPropertyChanged();
        }
    }

    public float VolumeScalar => _volume;
    public float LeftScalar => _leftVolume;
    public float RightScalar => _rightVolume;

    public string TitleText => _isHebrew ? $"🎧  פלט מקביל #{_index}" : $"🎧  Mirrored Output #{_index}";
    public string VolumeLabel => _isHebrew ? "עוצמה" : "Volume";
    public string FormatBadge => _selectedDevice?.FormatBadge ?? string.Empty;
    public string VolumePercentText => $"{(int)VolumePercent}%";
    public string LeftPercentText => $"{(int)LeftPercent}%";
    public string RightPercentText => $"{(int)RightPercent}%";
    public string MuteText => _isMuted ? (_isHebrew ? "🔇 מושתק" : "🔇 Muted") : (_isHebrew ? "🔊 השתק" : "🔊 Mute");
    public MediaBrush MuteBackground =>
        (MediaBrush)System.Windows.Application.Current.Resources[_isMuted ? "MuteActiveBgBrush" : "SubtleBtnBgBrush"];

    public MediaBrush MuteForeground =>
        (MediaBrush)System.Windows.Application.Current.Resources[_isMuted ? "MuteActiveFgBrush" : "TextPrimaryBrush"];

    public void RefreshTheme()
    {
        OnPropertyChanged(nameof(MuteBackground));
        OnPropertyChanged(nameof(MuteForeground));
    }

    public MirrorTargetConfig ToConfig() => new()
    {
        DeviceId = _selectedDevice?.Id ?? string.Empty,
        Volume = _volume,
        LeftVolume = _leftVolume,
        RightVolume = _rightVolume,
        IsMuted = _isMuted
    };

    private void OnPropertyChanged([CallerMemberName] string? name = null) =>
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));
}
