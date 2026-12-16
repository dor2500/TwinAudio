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

    public IReadOnlyList<AudioDeviceInfo> GetPlaybackDevices()
    {
        string? defaultId = null;
        try
        {
            using var defaultDevice = _enumerator.GetDefaultAudioEndpoint(DataFlow.Render, Role.Multimedia);
            defaultId = defaultDevice.ID;
        }
        catch
        {
            // No default playback device available
        }

        var list = new List<AudioDeviceInfo>();
        var collection = _enumerator.EnumerateAudioEndPoints(DataFlow.Render, DeviceState.Active);

        foreach (var device in collection)
        {
            using (device)
            {
                try
                {
                    var mixFormat = device.AudioClient.MixFormat;
                    var isUsb = IsUsbDevice(device);

                    list.Add(new AudioDeviceInfo
                    {
                        Id = device.ID,
                        FriendlyName = device.FriendlyName,
                        DeviceName = device.DeviceFriendlyName,
                        IsDefault = device.ID == defaultId,
                        IsUsb = isUsb,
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
            .ThenByDescending(d => d.IsUsb)
            .ThenBy(d => d.FriendlyName, StringComparer.OrdinalIgnoreCase)
            .ToList();
    }

    private static bool IsUsbDevice(MMDevice device)
    {
        try
        {
            if (device.FriendlyName.Contains("USB", StringComparison.OrdinalIgnoreCase) ||
                device.DeviceFriendlyName.Contains("USB", StringComparison.OrdinalIgnoreCase))
            {
                return true;
            }

            // PKEY_Device_EnumeratorName {A45C254E-DF1C-4EFD-8020-67D146A850E0}, 24
            var enumeratorKey = new PropertyKey(new Guid("A45C254E-DF1C-4EFD-8020-67D146A850E0"), 24);
            if (device.Properties.Contains(enumeratorKey))
            {
                var value = device.Properties[enumeratorKey].Value?.ToString();
                if (!string.IsNullOrEmpty(value) &&
                    value.Contains("USB", StringComparison.OrdinalIgnoreCase))
                {
                    return true;
                }
            }
        }
        catch
        {
            // Ignore property access failures
        }

        return false;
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
