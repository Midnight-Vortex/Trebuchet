using System.Text.Json;
using System.Text.Json.Serialization;
using TrebuchetLib.DiscordBot;

namespace TrebuchetLib.ModApi;

public sealed record ModApiConnection(string IpAddress, int Port, string Password);

/// <summary>A mod of the list. Preview: the https address of its workshop picture (empty when unknown).</summary>
public sealed record ModApiMod(string Id, string Title, ulong TimeUpdated, bool NeedsUpdate, string Preview);

public sealed record ModApiStatus(
    string State,
    int Players,
    int MaxPlayers,
    string? StartedUtc,
    string Pending,
    string? PendingAtUtc,
    string? PausedUntilUtc,
    bool Countdown);

/// <summary>What push.php receives (version 1 of the API). Mod IDs are text: JSON readers lose digits above 2^53.</summary>
public sealed record ModApiPayload(
    int Version,
    string Server,
    string Name,
    ModApiConnection Connection,
    IReadOnlyList<string> Modlist,
    int LocalMods,
    IReadOnlyList<ModApiMod> Mods,
    ModApiStatus Status,
    string SentUtc);

[JsonSourceGenerationOptions(WriteIndented = false)]
[JsonSerializable(typeof(ModApiPayload))]
internal sealed partial class ModApiJsonContext : JsonSerializerContext;

/// <summary>What the server instance runs, read on the launcher thread.</summary>
/// <param name="ModList">The entries of the mod list the instance starts with, in server order (IDs or paths).</param>
public sealed record ModApiServerInfo(IReadOnlyList<string> ModList, string ServerName, int Port, string Password);

/// <summary>Builds the push from plain values. No I/O: the same input gives the same JSON.</summary>
public static class ModApiPayloadBuilder
{
    public const int ApiVersion = 1;

    /// <param name="address">The address players connect to; one the API would refuse is sent empty (no connection).</param>
    /// <param name="versions">The last mod versions the update check found, null when it has not run yet.</param>
    /// <param name="status">The state of the instance, null when the launcher does not know it (sent as stopped).</param>
    public static ModApiPayload Build(string serverId, ModApiServerInfo info, string? statusName, string address, bool sendPassword,
        IReadOnlyList<BotModVersion>? versions, BotServerStatus? status, DateTime utcNow)
    {
        if (!ModApiRules.IsValidServerId(serverId)) throw new ArgumentException("Not a valid server ID.", nameof(serverId));

        // Only Steam Workshop mods go out, in the order of the server. A local pak is counted, its path never leaves.
        var modlist = new List<string>(info.ModList.Count);
        var seen = new HashSet<ulong>();
        var localMods = 0;
        foreach (var entry in info.ModList)
        {
            if (string.IsNullOrWhiteSpace(entry)) continue;
            if (ModListUtil.TryParseModId(entry.Trim(), out var id) && id > 0)
            {
                if (seen.Add(id)) modlist.Add(id.ToString(System.Globalization.CultureInfo.InvariantCulture));
            }
            else
            {
                localMods++;
            }
        }

        var order = modlist.Select((id, index) => (id, index)).ToDictionary(x => x.id, x => x.index);
        var mods = (versions ?? [])
            .Select(x => (mod: x, id: x.Id.ToString(System.Globalization.CultureInfo.InvariantCulture)))
            .Where(x => order.ContainsKey(x.id))
            .GroupBy(x => x.id).Select(x => x.First())
            .OrderBy(x => order[x.id])
            .Select(x => new ModApiMod(x.id, ModApiRules.Clean(x.mod.Title, ModApiRules.MaxTitleLength), x.mod.TimeUpdated, x.mod.NeedsUpdate,
                ModApiRules.CleanPreview(x.mod.PreviewUrl)))
            .ToList();

        var name = ModApiRules.Clean(statusName, ModApiRules.MaxNameLength);
        if (name.Length == 0) name = ModApiRules.Clean(info.ServerName, ModApiRules.MaxNameLength);
        if (name.Length == 0) name = serverId;

        var host = address.Trim();
        if (!ModApiRules.IsValidHost(host)) host = string.Empty;
        var password = sendPassword ? ModApiRules.Clean(info.Password, ModApiRules.MaxPasswordLength) : string.Empty;

        return new ModApiPayload(
            ApiVersion,
            serverId,
            name,
            new ModApiConnection(host, info.Port, password),
            modlist,
            localMods,
            mods,
            BuildStatus(status),
            ModApiRules.FormatUtc(utcNow)!);
    }

    public static ModApiStatus BuildStatus(BotServerStatus? status)
    {
        if (status is null) return new ModApiStatus(nameof(BotServerState.Stopped), 0, 0, null, nameof(BotPendingAction.None), null, null, false);
        return new ModApiStatus(
            status.State.ToString(),
            Math.Max(0, status.Players),
            Math.Max(0, status.MaxPlayers),
            ModApiRules.FormatUtc(status.StartedUtc),
            status.Pending.ToString(),
            ModApiRules.FormatUtc(status.PendingAtUtc),
            ModApiRules.FormatUtc(status.PausedUntilUtc),
            status.Countdown);
    }

    public static string ToJson(ModApiPayload payload) => JsonSerializer.Serialize(payload, ModApiJsonContext.Default.ModApiPayload);
}
