namespace TrebuchetLib.ModApi;

/// <summary>
/// Settings of the Mod API push: Trebuchet sends the mod list, the mod versions and the state of one server instance to a
/// small PHP API on a web server, where the players' launchers read it. One file per game edition next to
/// settings.&lt;edition&gt;.json. It holds no secret: the key lives in its own protected file (<see cref="ModApiKeyStore"/>).
/// </summary>
public sealed class ModApiConfig : ConfigFile<ModApiConfig>
{
    public const string DefaultServerId = "default";

    // A hand edited file may say null: that means "nothing", never a crash.
    private string _pushUrl = string.Empty;
    private string _serverId = DefaultServerId;
    private string _publicAddress = string.Empty;

    /// <summary>Push automatically (at start, on changes and every minute). Off until someone switches it on.</summary>
    public bool Enabled { get; set; }

    /// <summary>The address of push.php, https only (http only for this computer, for tests).</summary>
    public string PushUrl
    {
        get => _pushUrl;
        set => _pushUrl = value?.Trim() ?? string.Empty;
    }

    /// <summary>The server instance (0 based) whose mod list and state are sent.</summary>
    public int Instance { get; set; }

    /// <summary>The ID of the server on the API (its key in config.php): a-z, 0-9, _ and -, at most 32 characters.</summary>
    public string ServerId
    {
        get => _serverId;
        set => _serverId = string.IsNullOrWhiteSpace(value) ? DefaultServerId : value.Trim();
    }

    /// <summary>The address players connect to (IP or host name). Empty: the external IP of this computer.</summary>
    public string PublicAddress
    {
        get => _publicAddress;
        set => _publicAddress = value?.Trim() ?? string.Empty;
    }

    /// <summary>Send the server password with the connection. Off by default: the API is public.</summary>
    public bool SendPassword { get; set; }

    public static string GetPath(GameEdition edition)
    {
        var folder = Services.AppSetup.GetAppConfigDirectory();
        if (!folder.Exists) Directory.CreateDirectory(folder.FullName);
        return Path.Combine(folder.FullName, $"modapi.{edition.ToString().ToLowerInvariant()}.json");
    }

    public static string GetKeyPath(GameEdition edition) => Path.ChangeExtension(GetPath(edition), ".key");
}
