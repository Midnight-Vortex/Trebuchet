using System.Runtime.Versioning;
using System.Security.Cryptography;
using System.Text;
using TrebuchetLib.DiscordBot;

namespace TrebuchetLib.ModApi;

/// <summary>Windows data protection for the current user, with an entropy of its own (not the one of the bot token).</summary>
[SupportedOSPlatform("windows")]
public sealed class ModApiDpapiProtector : ISecretProtector
{
    private static readonly byte[] Entropy = Encoding.UTF8.GetBytes("Trebuchet.ModApi.Key.v1");

    public byte[] Protect(byte[] data) => ProtectedData.Protect(data, Entropy, DataProtectionScope.CurrentUser);
    public byte[] Unprotect(byte[] data) => ProtectedData.Unprotect(data, Entropy, DataProtectionScope.CurrentUser);
}

/// <summary>
/// The key of the Mod API. Like the bot token it is not part of the settings, of exports or of backups: it sits protected
/// in its own file, is never shown again after saving and never logged.
/// </summary>
public sealed class ModApiKeyStore
{
    private readonly string _path;
    private readonly ISecretProtector? _protector;

    public ModApiKeyStore(string path, ISecretProtector? protector = null)
    {
        _path = path;
        _protector = protector ?? (OperatingSystem.IsWindows() ? new ModApiDpapiProtector() : null);
    }

    public bool HasKey => File.Exists(_path);

    public bool CanSave => _protector is not null;

    /// <exception cref="ArgumentException">Not a key the API accepts.</exception>
    /// <exception cref="PlatformNotSupportedException">No protection available on this system.</exception>
    public void Save(string input)
    {
        if (!ModApiRules.TryNormalizeKey(input, out var key))
            throw new ArgumentException("This is not a Mod API key.", nameof(input));
        if (_protector is null)
            throw new PlatformNotSupportedException("The key can not be stored safely on this system.");

        var protectedBytes = _protector.Protect(Encoding.UTF8.GetBytes(key));
        var folder = Path.GetDirectoryName(_path);
        if (!string.IsNullOrEmpty(folder)) Directory.CreateDirectory(folder);
        // Temp file and swap: a crash during the write must not leave half a key.
        var temp = _path + ".tmp";
        File.WriteAllBytes(temp, protectedBytes);
        File.Move(temp, _path, overwrite: true);
        BotLogRedactor.RegisterSecret(key);
    }

    /// <returns>The key, or null when none is set or it can not be read (other user, damaged file).</returns>
    public string? Load()
    {
        if (_protector is null || !File.Exists(_path)) return null;
        try
        {
            var text = Encoding.UTF8.GetString(_protector.Unprotect(File.ReadAllBytes(_path)));
            if (!ModApiRules.TryNormalizeKey(text, out var key)) return null;
            BotLogRedactor.RegisterSecret(key);
            return key;
        }
        catch (Exception)
        {
            return null;
        }
    }

    public void Delete()
    {
        if (File.Exists(_path)) File.Delete(_path);
        if (File.Exists(_path + ".tmp")) File.Delete(_path + ".tmp");
    }
}
