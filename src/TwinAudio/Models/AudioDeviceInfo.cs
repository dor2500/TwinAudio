namespace TwinAudio.Models;

public enum AudioTransportType
{
    Other,
    Usb,
    Bluetooth,
    Virtual
}

public sealed class AudioDeviceInfo
{
    public required string Id { get; init; }
    public required string FriendlyName { get; init; }
    public required string DeviceName { get; init; }
    public bool IsDefault { get; init; }
    public AudioTransportType Transport { get; init; }
    public bool IsUsb => Transport == AudioTransportType.Usb;
    public bool IsBluetooth => Transport == AudioTransportType.Bluetooth;
    public bool IsVirtual => Transport == AudioTransportType.Virtual;
    public int SampleRate { get; init; }
    public int Channels { get; init; }

    public string DisplayLabel =>
        IsDefault ? $"{FriendlyName} (Default)" : FriendlyName;

    public string FormatBadge
    {
        get
        {
            var transportLabel = Transport switch
            {
                AudioTransportType.Usb => "USB",
                AudioTransportType.Bluetooth => "Bluetooth",
                AudioTransportType.Virtual => "Virtual",
                _ => "Audio"
            };
            return $"{transportLabel} • {SampleRate / 1000.0:0.#} kHz • {Channels}ch";
        }
    }

    public override string ToString() => DisplayLabel;
}
