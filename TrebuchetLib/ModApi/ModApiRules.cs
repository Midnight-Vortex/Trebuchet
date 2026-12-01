using System.Globalization;
using System.Net;
using System.Text;
using System.Text.RegularExpressions;

namespace TrebuchetLib.ModApi;

public enum ModApiUrlProblem { None, Empty, Invalid, NotHttps, Credentials }

/// <summary>The rules the PHP API checks, applied before anything is sent, and the cleaning of the values that go out.</summary>
public static partial class ModApiRules
{
    public const int MinKeyLength = 32;
    public const int MaxKeyLength = 512;
    public const int MaxNameLength = 64;
    public const int MaxTitleLength = 128;
    public const int MaxPasswordLength = 64;
    public const int MaxHostLength = 253;
    public const int MaxPreviewLength = 512;

    [GeneratedRegex("^[a-z0-9_-]{1,32}$", RegexOptions.CultureInvariant)]
    private static partial Regex ServerIdPattern();

    [GeneratedRegex("^[A-Za-z0-9._~+/=-]+$", RegexOptions.CultureInvariant)]
    private static partial Regex KeyPattern();

    [GeneratedRegex(@"^[a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?(\.[a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?)*$", RegexOptions.CultureInvariant)]
    private static partial Regex HostPattern();

    public static bool IsValidServerId(string? id) => !string.IsNullOrEmpty(id) && ServerIdPattern().IsMatch(id);

    /// <summary>A key as genkey.php makes it (base64url) or any other one of 32 to 512 characters without spaces.</summary>
    public static bool TryNormalizeKey(string? input, out string key)
    {
        key = input?.Trim() ?? string.Empty;
        if (key.Length is < MinKeyLength or > MaxKeyLength || !KeyPattern().IsMatch(key))
        {
            key = string.Empty;
            return false;
        }
        return true;
    }

    /// <summary>An IP address or a host name the API accepts.</summary>
    public static bool IsValidHost(string? host) =>
        !string.IsNullOrEmpty(host) && host.Length <= MaxHostLength
        && (IPAddress.TryParse(host, out _) || HostPattern().IsMatch(host));

    /// <summary>
    /// The push address: https only, so the key never travels in clear text. http only for this computer
    /// (localhost, 127.0.0.1, ::1), to try the API out. No user name or password in the address.
    /// </summary>
    public static bool TryValidatePushUrl(string? text, out Uri? uri, out ModApiUrlProblem problem)
    {
        uri = null;
        text = text?.Trim();
        if (string.IsNullOrEmpty(text))
        {
            problem = ModApiUrlProblem.Empty;
            return false;
        }
        if (!Uri.TryCreate(text, UriKind.Absolute, out var parsed) || string.IsNullOrEmpty(parsed.Host)
            || (parsed.Scheme != Uri.UriSchemeHttps && parsed.Scheme != Uri.UriSchemeHttp))
        {
            problem = ModApiUrlProblem.Invalid;
            return false;
        }
        if (!string.IsNullOrEmpty(parsed.UserInfo))
        {
            problem = ModApiUrlProblem.Credentials;
            return false;
        }
        if (parsed.Scheme == Uri.UriSchemeHttp && !parsed.IsLoopback)
        {
            problem = ModApiUrlProblem.NotHttps;
            return false;
        }
        uri = parsed;
        problem = ModApiUrlProblem.None;
        return true;
    }

    /// <summary>The address for the log: scheme, host, port and path. Never the query (it could carry a secret).</summary>
    public static string ForLog(Uri uri) => uri.GetLeftPart(UriPartial.Path);

    /// <summary>One clean line of at most <paramref name="max"/> characters: control characters become spaces, a surrogate pair is never cut.</summary>
    public static string Clean(string? text, int max)
    {
        if (string.IsNullOrEmpty(text)) return string.Empty;
        var builder = new StringBuilder(Math.Min(text.Length, max));
        foreach (var rune in text.EnumerateRunes())
        {
            var value = Rune.IsControl(rune) ? new Rune(' ') : rune;
            if (builder.Length + value.Utf16SequenceLength > max) break;
            builder.Append(value.ToString());
        }
        return builder.ToString().Trim();
    }

    /// <summary>
    /// The workshop picture of a mod for the status page: an https address without user name or password, at most
    /// <see cref="MaxPreviewLength"/> characters, otherwise empty. Which hosts it may come from decides push.php.
    /// </summary>
    public static string CleanPreview(string? url)
    {
        if (string.IsNullOrWhiteSpace(url) || !Uri.TryCreate(url.Trim(), UriKind.Absolute, out var parsed)
            || parsed.Scheme != Uri.UriSchemeHttps || !string.IsNullOrEmpty(parsed.UserInfo)) return string.Empty;
        var text = parsed.AbsoluteUri;
        return text.Length <= MaxPreviewLength ? text : string.Empty;
    }

    /// <summary>UTC as the API wants it: 2026-11-30T18:00:00Z. A time without kind counts as UTC.</summary>
    public static string? FormatUtc(DateTime? time)
    {
        if (time is not { } value) return null;
        var utc = value.Kind == DateTimeKind.Local ? value.ToUniversalTime() : DateTime.SpecifyKind(value, DateTimeKind.Utc);
        return utc.ToString("yyyy-MM-dd'T'HH:mm:ss'Z'", CultureInfo.InvariantCulture);
    }
}
