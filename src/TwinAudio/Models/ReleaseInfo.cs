namespace TwinAudio.Models;

public sealed class ReleaseInfo
{
    public required string TagName { get; init; }
    public required Version Version { get; init; }
    public required string HtmlUrl { get; init; }
    public string? ReleaseNotes { get; init; }
    public string? InstallerDownloadUrl { get; init; }
    public string? InstallerFileName { get; init; }
    public long InstallerSizeBytes { get; init; }
    public DateTimeOffset? PublishedAt { get; init; }
}
