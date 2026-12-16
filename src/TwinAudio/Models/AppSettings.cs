namespace TwinAudio.Models;

public sealed class AppSettings
{
    public string? PrimaryDeviceId { get; set; }
    public string? SecondaryDeviceId { get; set; }

    public float PrimaryVolume { get; set; } = 1.0f;
    public float PrimaryLeftVolume { get; set; } = 1.0f;
    public float PrimaryRightVolume { get; set; } = 1.0f;
    public bool IsPrimaryMuted { get; set; }

    public float SecondaryVolume { get; set; } = 1.0f;
    public float SecondaryLeftVolume { get; set; } = 1.0f;
    public float SecondaryRightVolume { get; set; } = 1.0f;
    public bool IsSecondaryMuted { get; set; }

    public int BufferLatencyMs { get; set; } = 25;
    public bool AutoMirrorOnStart { get; set; } = true;
    public bool AutoReconnect { get; set; } = true;
    public bool MinimizeToTray { get; set; } = true;
    public bool CheckUpdatesOnStart { get; set; } = true;
    public string Language { get; set; } = "en";
}
