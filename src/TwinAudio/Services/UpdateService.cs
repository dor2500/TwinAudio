using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Reflection;
using System.Text.Json;
using TwinAudio.Models;

namespace TwinAudio.Services;

public sealed class UpdateService
{
    public const string RepoOwner = "dor2500";
    public const string RepoName = "TwinAudio";
    private static readonly string LatestReleaseApiUrl =
        $"https://api.github.com/repos/{RepoOwner}/{RepoName}/releases/latest";

    private static readonly HttpClient Http = CreateHttpClient();

    public static Version CurrentVersion
    {
        get
        {
            var v = Assembly.GetExecutingAssembly().GetName().Version;
            return v is null ? new Version(1, 0, 0) : new Version(v.Major, v.Minor, Math.Max(0, v.Build));
        }
    }

    public static string CurrentVersionString =>
        $"v{CurrentVersion.Major}.{CurrentVersion.Minor}.{CurrentVersion.Build}";

    public async Task<(bool UpdateAvailable, ReleaseInfo? Release, string? Error)> CheckForUpdatesAsync(
        CancellationToken ct = default)
    {
        try
        {
            using var response = await Http.GetAsync(LatestReleaseApiUrl, ct);
            if (!response.IsSuccessStatusCode)
            {
                return (false, null, $"GitHub API returned {(int)response.StatusCode}");
            }

            await using var stream = await response.Content.ReadAsStreamAsync(ct);
            using var doc = await JsonDocument.ParseAsync(stream, cancellationToken: ct);
            var root = doc.RootElement;

            var tagName = root.GetProperty("tag_name").GetString() ?? "v0.0.0";
            var cleanTag = tagName.TrimStart('v', 'V');
            if (!Version.TryParse(cleanTag, out var remoteVersion))
            {
                return (false, null, $"Invalid release tag: {tagName}");
            }

            var normalizedRemote = new Version(
                remoteVersion.Major,
                remoteVersion.Minor,
                Math.Max(0, remoteVersion.Build));

            string? installerUrl = null;
            string? installerName = null;
            long installerSize = 0;

            if (root.TryGetProperty("assets", out var assets) && assets.ValueKind == JsonValueKind.Array)
            {
                foreach (var asset in assets.EnumerateArray())
                {
                    var name = asset.GetProperty("name").GetString() ?? "";
                    if (name.EndsWith(".exe", StringComparison.OrdinalIgnoreCase))
                    {
                        installerName = name;
                        installerUrl = asset.GetProperty("browser_download_url").GetString();
                        installerSize = asset.TryGetProperty("size", out var sz) ? sz.GetInt64() : 0;
                        break;
                    }
                }
            }

            var release = new ReleaseInfo
            {
                TagName = tagName,
                Version = normalizedRemote,
                HtmlUrl = root.GetProperty("html_url").GetString() ?? $"https://github.com/{RepoOwner}/{RepoName}/releases",
                ReleaseNotes = root.TryGetProperty("body", out var body) ? body.GetString() : null,
                InstallerDownloadUrl = installerUrl,
                InstallerFileName = installerName,
                InstallerSizeBytes = installerSize,
                PublishedAt = root.TryGetProperty("published_at", out var pub) &&
                              DateTimeOffset.TryParse(pub.GetString(), out var dt)
                    ? dt
                    : null
            };

            bool isNewer = normalizedRemote > CurrentVersion;
            return (isNewer, release, null);
        }
        catch (Exception ex)
        {
            return (false, null, ex.Message);
        }
    }

    public async Task DownloadAndRunInstallerAsync(
        ReleaseInfo release,
        IProgress<double>? progress = null,
        CancellationToken ct = default)
    {
        if (string.IsNullOrWhiteSpace(release.InstallerDownloadUrl))
        {
            Process.Start(new ProcessStartInfo(release.HtmlUrl) { UseShellExecute = true });
            return;
        }

        var fileName = string.IsNullOrWhiteSpace(release.InstallerFileName)
            ? "TwinAudio-Setup.exe"
            : release.InstallerFileName;

        var tempPath = Path.Combine(Path.GetTempPath(), fileName);

        using (var response = await Http.GetAsync(release.InstallerDownloadUrl, HttpCompletionOption.ResponseHeadersRead, ct))
        {
            response.EnsureSuccessStatusCode();
            var totalBytes = response.Content.Headers.ContentLength ?? release.InstallerSizeBytes;

            await using var contentStream = await response.Content.ReadAsStreamAsync(ct);
            await using var fileStream = new FileStream(tempPath, FileMode.Create, FileAccess.Write, FileShare.None, 81920, true);

            var buffer = new byte[81920];
            long totalRead = 0;
            int read;

            while ((read = await contentStream.ReadAsync(buffer, ct)) > 0)
            {
                await fileStream.WriteAsync(buffer.AsMemory(0, read), ct);
                totalRead += read;
                if (totalBytes > 0)
                {
                    progress?.Report((double)totalRead / totalBytes * 100.0);
                }
            }
        }

        progress?.Report(100.0);

        Process.Start(new ProcessStartInfo
        {
            FileName = tempPath,
            Arguments = "/SILENT /CLOSEAPPLICATIONS /RESTARTAPPLICATIONS",
            UseShellExecute = true
        });
    }

    private static HttpClient CreateHttpClient()
    {
        var client = new HttpClient { Timeout = TimeSpan.FromSeconds(30) };
        client.DefaultRequestHeaders.UserAgent.Add(new ProductInfoHeaderValue("TwinAudio", "1.0"));
        client.DefaultRequestHeaders.Accept.Add(new MediaTypeWithQualityHeaderValue("application/vnd.github+json"));
        return client;
    }
}
