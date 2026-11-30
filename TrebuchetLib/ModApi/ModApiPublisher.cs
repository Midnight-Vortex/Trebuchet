using System.Net;
using System.Net.Http.Headers;
using System.Text;
using System.Text.Json;
using Microsoft.Extensions.Logging;
using TrebuchetLib.DiscordBot;
using TrebuchetLib.Services;

namespace TrebuchetLib.ModApi;

public enum ModApiPushOutcome
{
    Sent,
    /// <summary>Automatic sending is off.</summary>
    Disabled,
    /// <summary>No push address set.</summary>
    NotConfigured,
    InvalidUrl,
    InvalidServerId,
    InvalidInstance,
    NoKey,
    /// <summary>The launcher did not answer in time.</summary>
    LauncherUnavailable,
    /// <summary>401 or 403: the key is wrong or belongs to another server ID.</summary>
    Unauthorized,
    /// <summary>400: the API refused the content (the reason is in the detail).</summary>
    Rejected,
    TooLarge,
    /// <summary>A redirect: it is not followed (the key would go along).</summary>
    Redirected,
    ServerError,
    Unreachable,
    Cancelled
}

/// <param name="Detail">Short text for the panel and the log. Never the key, never the query of the address.</param>
public sealed record ModApiPushResult(ModApiPushOutcome Outcome, int StatusCode = 0, string Detail = "")
{
    public bool Success => Outcome == ModApiPushOutcome.Sent;
}

/// <summary>Reads what a server instance runs. Implementations never throw: null when it can not be read.</summary>
public interface IModApiSource
{
    Task<ModApiServerInfo?> GetServerInfoAsync(int instance, CancellationToken token);
}

/// <summary>
/// The mod list and the save of an instance, resolved exactly like the dashboard and the start do it
/// (<c>ResolveModList(Config.GetInstanceModlist(i))</c>), on the launcher thread.
/// </summary>
public sealed class LauncherModApiSource(AppSetup setup, AppFiles files, IBotDispatcher dispatcher, ILogger<LauncherModApiSource> logger) : IModApiSource
{
    private static readonly TimeSpan Limit = TimeSpan.FromSeconds(30);

    public async Task<ModApiServerInfo?> GetServerInfoAsync(int instance, CancellationToken token)
    {
        try
        {
            return await dispatcher.InvokeAsync(() => Task.FromResult(Read(instance))).WaitAsync(Limit, token).ConfigureAwait(false);
        }
        catch (OperationCanceledException)
        {
            return null;
        }
        catch (TimeoutException)
        {
            return null;
        }
        catch (Exception ex)
        {
            logger.LogDebug(ex, "Mod API: could not read the server instance {Instance}", instance);
            return null;
        }
    }

    private ModApiServerInfo? Read(int instance)
    {
        if (instance < 0 || instance >= setup.Config.ServerInstanceCount) return null;
        var list = files.ResolveModList(setup.Config.GetInstanceModlist(instance));
        IReadOnlyList<string> mods = list.TryGetModList(out var entries) ? entries.ToList() : [];
        var profile = files.Server.TryResolve(setup.Config.GetInstanceProfile(instance), out var reference) ? reference.Get() : null;
        return new ModApiServerInfo(mods, profile?.ServerName ?? string.Empty,
            profile?.GameClientPort ?? ServerProfile.GameClientPortDefault, profile?.ServerPassword ?? string.Empty);
    }
}

/// <summary>
/// Sends the state of the chosen server instance to the Mod API: at start, a few seconds after the state of a server
/// changed, after every check of the mod versions and once a minute (so the API never shows it as stale). Works without
/// the Discord bot. Never blocks the launcher thread (only short reads go there), never follows a redirect, never logs the
/// key or the query of the address, and after failures waits longer and longer (1 to 10 minutes).
/// </summary>
public sealed class ModApiPublisher : IDisposable
{
    public static readonly TimeSpan RequestTimeout = TimeSpan.FromSeconds(15);
    public static readonly TimeSpan MinBackoff = TimeSpan.FromMinutes(1);
    public static readonly TimeSpan MaxBackoff = TimeSpan.FromMinutes(10);

    private readonly ModApiConfig _config;
    private readonly ModApiKeyStore _keys;
    private readonly IBotActions _actions;
    private readonly IBotModUpdates? _modUpdates;
    private readonly IModApiSource _source;
    private readonly ILogger<ModApiPublisher> _logger;
    private readonly Func<CancellationToken, Task<string>> _externalIp;
    private readonly HttpClient _http;
    private readonly SemaphoreSlim _sendGate = new(1, 1);
    private readonly SemaphoreSlim _signal = new(0, 1);
    private readonly object _lock = new();
    private CancellationTokenSource? _cts;
    private Task? _loop;
    private IReadOnlyList<BotModVersion>? _versions;
    private string _lastReported = string.Empty;
    private volatile bool _resetBackoff;
    private bool _disposed;

    public ModApiPublisher(ModApiConfig config, ModApiKeyStore keys, IBotActions actions, IModApiSource source,
        ILogger<ModApiPublisher> logger, HttpMessageHandler? handler = null, Func<CancellationToken, Task<string>>? externalIp = null)
    {
        _config = config;
        _keys = keys;
        _actions = actions;
        _source = source;
        _logger = logger;
        _externalIp = externalIp ?? (token => ExternalIpProvider.GetAsync(false, token));
        _http = handler is null
            ? new HttpClient(new SocketsHttpHandler { AllowAutoRedirect = false, UseCookies = false })
            : new HttpClient(handler, disposeHandler: false);
        _http.Timeout = Timeout.InfiniteTimeSpan;
        _modUpdates = actions as IBotModUpdates;
        _actions.StatusChanged += OnStatusChanged;
        if (_modUpdates is not null) _modUpdates.ModVersionsChecked += OnModVersionsChecked;
    }

    /// <summary>Time between two automatic pushes when nothing changes.</summary>
    public TimeSpan HeartbeatInterval { get; init; } = TimeSpan.FromSeconds(60);
    /// <summary>Changes are collected this long before they are sent (a start raises several in a row).</summary>
    public TimeSpan DebounceDelay { get; init; } = TimeSpan.FromSeconds(3);
    /// <summary>The first push after <see cref="Start"/>.</summary>
    public TimeSpan StartDelay { get; init; } = TimeSpan.FromSeconds(5);

    /// <summary>The result of the last push (automatic or by hand), null before the first one.</summary>
    public ModApiPushResult? LastResult { get; private set; }
    public DateTime? LastResultUtc { get; private set; }

    public event EventHandler<ModApiPushResult>? PushCompleted;

    public void Start()
    {
        lock (_lock)
        {
            if (_disposed || _loop is not null) return;
            _cts = new CancellationTokenSource();
            var token = _cts.Token;
            _loop = Task.Run(() => RunAsync(token));
        }
    }

    /// <summary>The settings or the key changed: send soon, and a failure before does not hold it back.</summary>
    public void SettingsChanged()
    {
        _resetBackoff = true;
        Signal();
    }

    /// <summary>Sends right now, also when automatic sending is off (the button of the settings).</summary>
    public Task<ModApiPushResult> SendNowAsync(CancellationToken token) => PushAsync(automatic: false, token);

    private void OnStatusChanged(object? sender, EventArgs e) => Signal();

    private void OnModVersionsChecked(object? sender, IReadOnlyList<BotModVersion> versions)
    {
        _versions = versions;
        Signal();
    }

    private void Signal()
    {
        try
        {
            if (_signal.CurrentCount == 0) _signal.Release();
        }
        catch (SemaphoreFullException)
        {
            // Already signalled.
        }
        catch (ObjectDisposedException)
        {
            // Closing.
        }
    }

    private async Task RunAsync(CancellationToken token)
    {
        var wait = StartDelay;
        var failures = 0;
        var retryAt = DateTime.MinValue;
        while (!token.IsCancellationRequested)
        {
            bool signalled;
            try
            {
                signalled = await _signal.WaitAsync(wait, token).ConfigureAwait(false);
                if (signalled)
                {
                    await Task.Delay(DebounceDelay, token).ConfigureAwait(false);
                    // What came in during the wait is part of this push.
                    while (_signal.CurrentCount > 0) await _signal.WaitAsync(0, token).ConfigureAwait(false);
                }
            }
            catch (OperationCanceledException)
            {
                break;
            }

            if (_resetBackoff)
            {
                _resetBackoff = false;
                failures = 0;
            }
            else if (signalled && failures > 0 && DateTime.UtcNow < retryAt)
            {
                // A change while the API fails does not shorten the wait.
                wait = retryAt - DateTime.UtcNow;
                continue;
            }

            ModApiPushResult result;
            try
            {
                result = await PushAsync(automatic: true, token).ConfigureAwait(false);
            }
            catch (OperationCanceledException)
            {
                break;
            }
            catch (Exception ex)
            {
                _logger.LogError(ex, "Mod API: the push failed");
                result = new ModApiPushResult(ModApiPushOutcome.Unreachable);
            }

            if (result.Outcome == ModApiPushOutcome.Cancelled) break;
            if (result.Success || !IsFailure(result.Outcome))
            {
                failures = 0;
                wait = HeartbeatInterval;
            }
            else
            {
                failures++;
                wait = Backoff(failures);
                retryAt = DateTime.UtcNow + wait;
            }
        }
    }

    /// <summary>1, 2, 4, 8 and then 10 minutes.</summary>
    public static TimeSpan Backoff(int failures)
    {
        var minutes = MinBackoff.TotalMinutes * Math.Pow(2, Math.Clamp(failures - 1, 0, 10));
        return TimeSpan.FromMinutes(Math.Min(minutes, MaxBackoff.TotalMinutes));
    }

    /// <summary>Settings that are off or missing are no failure: nothing is retried sooner or later than usual.</summary>
    private static bool IsFailure(ModApiPushOutcome outcome) => outcome is not (ModApiPushOutcome.Disabled or ModApiPushOutcome.NotConfigured
        or ModApiPushOutcome.InvalidUrl or ModApiPushOutcome.InvalidServerId or ModApiPushOutcome.InvalidInstance or ModApiPushOutcome.NoKey);

    private async Task<ModApiPushResult> PushAsync(bool automatic, CancellationToken token)
    {
        try
        {
            await _sendGate.WaitAsync(token).ConfigureAwait(false);
        }
        catch (OperationCanceledException)
        {
            return new ModApiPushResult(ModApiPushOutcome.Cancelled);
        }
        catch (ObjectDisposedException)
        {
            return new ModApiPushResult(ModApiPushOutcome.Cancelled);
        }
        try
        {
            var result = await PushCoreAsync(automatic, token).ConfigureAwait(false);
            if (result.Outcome != ModApiPushOutcome.Cancelled)
            {
                LastResult = result;
                LastResultUtc = DateTime.UtcNow;
                Report(result);
                try
                {
                    PushCompleted?.Invoke(this, result);
                }
                catch (Exception ex)
                {
                    _logger.LogDebug(ex, "Mod API: a listener of the push failed");
                }
            }
            return result;
        }
        finally
        {
            _sendGate.Release();
        }
    }

    private async Task<ModApiPushResult> PushCoreAsync(bool automatic, CancellationToken token)
    {
        // One read of the settings: the panel may change them meanwhile.
        var enabled = _config.Enabled;
        var url = _config.PushUrl;
        var instance = _config.Instance;
        var serverId = _config.ServerId;
        var publicAddress = _config.PublicAddress;
        var sendPassword = _config.SendPassword;

        if (automatic && !enabled) return new ModApiPushResult(ModApiPushOutcome.Disabled);
        if (!ModApiRules.TryValidatePushUrl(url, out var uri, out var problem) || uri is null)
            return new ModApiPushResult(problem == ModApiUrlProblem.Empty ? ModApiPushOutcome.NotConfigured : ModApiPushOutcome.InvalidUrl,
                Detail: problem.ToString());
        if (!ModApiRules.IsValidServerId(serverId)) return new ModApiPushResult(ModApiPushOutcome.InvalidServerId);
        if (instance < 0 || instance >= _actions.InstanceCount) return new ModApiPushResult(ModApiPushOutcome.InvalidInstance);
        var key = _keys.Load();
        if (key is null) return new ModApiPushResult(ModApiPushOutcome.NoKey);

        var info = await _source.GetServerInfoAsync(instance, token).ConfigureAwait(false);
        if (token.IsCancellationRequested) return new ModApiPushResult(ModApiPushOutcome.Cancelled);
        if (info is null) return new ModApiPushResult(ModApiPushOutcome.LauncherUnavailable);
        var statuses = await _actions.GetStatusesAsync(token).ConfigureAwait(false);
        var status = statuses.FirstOrDefault(x => x.Instance == instance);

        var address = publicAddress;
        if (address.Length == 0)
        {
            try
            {
                address = await _externalIp(token).ConfigureAwait(false) ?? string.Empty;
            }
            catch (OperationCanceledException) when (token.IsCancellationRequested)
            {
                return new ModApiPushResult(ModApiPushOutcome.Cancelled);
            }
            catch (Exception)
            {
                address = string.Empty;
            }
        }

        var payload = ModApiPayloadBuilder.Build(serverId, info, status?.Name, address, sendPassword, _versions, status, DateTime.UtcNow);
        return await SendAsync(uri, key, ModApiPayloadBuilder.ToJson(payload), token).ConfigureAwait(false);
    }

    private async Task<ModApiPushResult> SendAsync(Uri uri, string key, string json, CancellationToken token)
    {
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(RequestTimeout);
        try
        {
            using var request = new HttpRequestMessage(HttpMethod.Post, uri);
            request.Headers.TryAddWithoutValidation("X-ModAPI-Key", key);
            request.Headers.Accept.Add(new MediaTypeWithQualityHeaderValue("application/json"));
            request.Content = new StringContent(json, Encoding.UTF8, "application/json");
            using var response = await _http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, timeout.Token).ConfigureAwait(false);
            var code = (int)response.StatusCode;
            if (response.IsSuccessStatusCode) return new ModApiPushResult(ModApiPushOutcome.Sent, code);
            return response.StatusCode switch
            {
                HttpStatusCode.Unauthorized or HttpStatusCode.Forbidden => new ModApiPushResult(ModApiPushOutcome.Unauthorized, code),
                HttpStatusCode.BadRequest => new ModApiPushResult(ModApiPushOutcome.Rejected, code, await ReadErrorAsync(response, timeout.Token).ConfigureAwait(false)),
                HttpStatusCode.RequestEntityTooLarge => new ModApiPushResult(ModApiPushOutcome.TooLarge, code),
                _ when code is >= 300 and < 400 => new ModApiPushResult(ModApiPushOutcome.Redirected, code),
                _ => new ModApiPushResult(ModApiPushOutcome.ServerError, code)
            };
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested)
        {
            return new ModApiPushResult(ModApiPushOutcome.Cancelled);
        }
        catch (OperationCanceledException)
        {
            return new ModApiPushResult(ModApiPushOutcome.Unreachable, Detail: "timeout");
        }
        catch (HttpRequestException ex)
        {
            return new ModApiPushResult(ModApiPushOutcome.Unreachable, Detail: ex.HttpRequestError.ToString());
        }
    }

    /// <summary>The short reason of a 400 ("invalid modlist entry"), cleaned; never more than a line.</summary>
    private static async Task<string> ReadErrorAsync(HttpResponseMessage response, CancellationToken token)
    {
        try
        {
            var text = await response.Content.ReadAsStringAsync(token).ConfigureAwait(false);
            if (text.Length > 1024) return string.Empty;
            using var document = JsonDocument.Parse(text);
            return document.RootElement.ValueKind == JsonValueKind.Object
                   && document.RootElement.TryGetProperty("error", out var error) && error.ValueKind == JsonValueKind.String
                ? ModApiRules.Clean(error.GetString(), 80)
                : string.Empty;
        }
        catch (Exception)
        {
            return string.Empty;
        }
    }

    /// <summary>Logs once per change of the outcome: a failing API every minute must not fill the log.</summary>
    private void Report(ModApiPushResult result)
    {
        var state = $"{result.Outcome}/{result.StatusCode}";
        lock (_lock)
        {
            if (state == _lastReported) return;
            _lastReported = state;
        }
        var target = ModApiRules.TryValidatePushUrl(_config.PushUrl, out var uri, out _) && uri is not null ? ModApiRules.ForLog(uri) : "-";
        if (result.Success)
            _logger.LogInformation("Mod API: sending to {Url} works", target);
        else if (IsFailure(result.Outcome))
            _logger.LogWarning("Mod API: sending to {Url} failed: {Outcome} {Code} {Detail}", target, result.Outcome, result.StatusCode,
                BotLogRedactor.Redact(result.Detail));
        else
            _logger.LogInformation("Mod API: not sending ({Outcome})", result.Outcome);
    }

    public void Dispose()
    {
        Task? loop;
        lock (_lock)
        {
            if (_disposed) return;
            _disposed = true;
            loop = _loop;
            _cts?.Cancel();
        }
        _actions.StatusChanged -= OnStatusChanged;
        if (_modUpdates is not null) _modUpdates.ModVersionsChecked -= OnModVersionsChecked;
        try
        {
            // A request under way ends with the token; closing never waits long.
            loop?.Wait(TimeSpan.FromSeconds(3));
        }
        catch (Exception)
        {
            // Ended with the cancellation.
        }
        _cts?.Dispose();
        _http.Dispose();
    }
}
