namespace TwinAudio.Models;

public sealed class AppSettings
{
    public string? PrimaryDeviceId { get; set; }
    public string? SecondaryDeviceId { get; set; }
    public float SecondaryVolume { get; set; } = 1.0f;
    public bool IsSecondaryMuted { get; set; }
    public int BufferLatencyMs { get; set; } = 25;
    public bool AutoMirrorOnStart { get; set; } = true;
    public bool AutoReconnect { get; set; } = true;
    public bool MinimizeToTray { get; set; } = true;
    public bool CheckUpdatesOnStart { get; set; } = true;
    public string Language { get; set; } = "en";
}
