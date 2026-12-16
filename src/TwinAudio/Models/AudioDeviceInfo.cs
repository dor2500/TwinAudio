namespace TwinAudio.Models;

public sealed class AudioDeviceInfo
{
    public required string Id { get; init; }
    public required string FriendlyName { get; init; }
    public required string DeviceName { get; init; }
    public bool IsDefault { get; init; }
    public bool IsUsb { get; init; }
    public int SampleRate { get; init; }
    public int Channels { get; init; }

    public string DisplayLabel =>
        IsDefault ? $"{FriendlyName} (Default)" : FriendlyName;

    public string FormatBadge =>
        $"{(IsUsb ? "USB" : "Audio")} • {SampleRate / 1000.0:0.#} kHz • {Channels}ch";

    public override string ToString() => DisplayLabel;
}
