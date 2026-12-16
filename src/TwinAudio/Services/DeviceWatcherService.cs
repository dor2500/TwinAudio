using NAudio.CoreAudioApi;
using NAudio.CoreAudioApi.Interfaces;
using TwinAudio.Models;

namespace TwinAudio.Services;

public sealed class DeviceWatcherService : IMMNotificationClient, IDisposable
{
    private readonly MMDeviceEnumerator _enumerator = new();
    private bool _disposed;

    public event Action? DevicesChanged;

    public DeviceWatcherService()
    {
        _enumerator.RegisterEndpointNotificationCallback(this);
    }

    public string? GetDefaultPlaybackDeviceId()
    {
        try
        {
            using var defaultDevice = _enumerator.GetDefaultAudioEndpoint(DataFlow.Render, Role.Multimedia);
            return defaultDevice.ID;
        }
        catch
        {
            return null;
        }
    }

    public IReadOnlyList<AudioDeviceInfo> GetPlaybackDevices()
    {
        string? defaultId = GetDefaultPlaybackDeviceId();

        var list = new List<AudioDeviceInfo>();
        var collection = _enumerator.EnumerateAudioEndPoints(DataFlow.Render, DeviceState.Active);

        foreach (var device in collection)
        {
            using (device)
            {
                try
                {
                    var mixFormat = device.AudioClient.MixFormat;
                    var transport = DetectTransport(device);

                    list.Add(new AudioDeviceInfo
                    {
                        Id = device.ID,
                        FriendlyName = device.FriendlyName,
                        DeviceName = device.DeviceFriendlyName,
                        IsDefault = device.ID == defaultId,
                        Transport = transport,
                        SampleRate = mixFormat.SampleRate,
                        Channels = mixFormat.Channels
                    });
                }
                catch
                {
                    // Skip devices that fail format inspection mid-removal
                }
            }
        }

        return list
            .OrderByDescending(d => d.IsDefault)
            .ThenByDescending(d => d.IsUsb || d.IsBluetooth)
            .ThenBy(d => d.FriendlyName.Contains("Hands-Free", StringComparison.OrdinalIgnoreCase))
            .ThenBy(d => d.FriendlyName, StringComparer.OrdinalIgnoreCase)
            .ToList();
    }

    public (float Master, float Left, float Right, bool Muted) GetEndpointVolume(string deviceId)
    {
        try
        {
            using var device = _enumerator.GetDevice(deviceId);
            var vol = device.AudioEndpointVolume;
            float master = vol.MasterVolumeLevelScalar;
            bool muted = vol.Mute;
            float left = 1.0f;
            float right = 1.0f;

            if (vol.Channels.Count >= 2 && master > 0.001f)
            {
                left = Math.Clamp(vol.Channels[0].VolumeLevelScalar / master, 0f, 1f);
                right = Math.Clamp(vol.Channels[1].VolumeLevelScalar / master, 0f, 1f);
            }

            return (master, left, right, muted);
        }
        catch
        {
            return (1.0f, 1.0f, 1.0f, false);
        }
    }

    public void SetEndpointVolume(string deviceId, float master, float left, float right, bool muted)
    {
        try
        {
            using var device = _enumerator.GetDevice(deviceId);
            var vol = device.AudioEndpointVolume;
            vol.Mute = muted;

            float clampedMaster = Math.Clamp(master, 0f, 1f);
            float clampedLeft = Math.Clamp(left, 0f, 1f);
            float clampedRight = Math.Clamp(right, 0f, 1f);

            if (vol.Channels.Count >= 2)
            {
                vol.Channels[0].VolumeLevelScalar = clampedMaster * clampedLeft;
                vol.Channels[1].VolumeLevelScalar = clampedMaster * clampedRight;
            }
            else
            {
                vol.MasterVolumeLevelScalar = clampedMaster;
            }
        }
        catch
        {
            // Ignore if endpoint does not support volume control or was removed
        }
    }

    public static AudioTransportType DetectTransport(MMDevice device)
    {
        try
        {
            if (device.FriendlyName.Contains("TwinAudio", StringComparison.OrdinalIgnoreCase) ||
                device.FriendlyName.Contains("CABLE Input", StringComparison.OrdinalIgnoreCase) ||
                device.FriendlyName.Contains("VB-Audio", StringComparison.OrdinalIgnoreCase) ||
                device.DeviceFriendlyName.Contains("VB-Audio", StringComparison.OrdinalIgnoreCase) ||
                device.FriendlyName.Contains("Virtual", StringComparison.OrdinalIgnoreCase))
            {
                return AudioTransportType.Virtual;
            }

            // PKEY_Device_EnumeratorName {A45C254E-DF1C-4EFD-8020-67D146A850E0}, 24
            var enumeratorKey = new PropertyKey(new Guid("A45C254E-DF1C-4EFD-8020-67D146A850E0"), 24);
            if (device.Properties.Contains(enumeratorKey))
            {
                var value = device.Properties[enumeratorKey].Value?.ToString() ?? "";
                if (value.Contains("BTH", StringComparison.OrdinalIgnoreCase))
                    return AudioTransportType.Bluetooth;
                if (value.Contains("USB", StringComparison.OrdinalIgnoreCase))
                    return AudioTransportType.Usb;
            }

            if (device.FriendlyName.Contains("Bluetooth", StringComparison.OrdinalIgnoreCase) ||
                device.DeviceFriendlyName.Contains("Bluetooth", StringComparison.OrdinalIgnoreCase) ||
                device.FriendlyName.Contains("Hands-Free", StringComparison.OrdinalIgnoreCase))
            {
                return AudioTransportType.Bluetooth;
            }

            if (device.FriendlyName.Contains("USB", StringComparison.OrdinalIgnoreCase) ||
                device.DeviceFriendlyName.Contains("USB", StringComparison.OrdinalIgnoreCase))
            {
                return AudioTransportType.Usb;
            }
        }
        catch
        {
            // Ignore property access failures
        }

        return AudioTransportType.Other;
    }

    public void OnDeviceStateChanged(string deviceId, DeviceState newState) => DevicesChanged?.Invoke();
    public void OnDeviceAdded(string pwstrDeviceId) => DevicesChanged?.Invoke();
    public void OnDeviceRemoved(string deviceId) => DevicesChanged?.Invoke();
    public void OnDefaultDeviceChanged(DataFlow flow, Role role, string defaultDeviceId)
    {
        if (flow == DataFlow.Render)
            DevicesChanged?.Invoke();
    }
    public void OnPropertyValueChanged(string pwstrDeviceId, PropertyKey key) { }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        try
        {
            _enumerator.UnregisterEndpointNotificationCallback(this);
        }
        catch
        {
            // Ignore during shutdown
        }
        _enumerator.Dispose();
    }
}
