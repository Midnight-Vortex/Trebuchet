using System.Diagnostics;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Text.Json;
using Microsoft.Extensions.Logging;
using TrebuchetLib;
using TrebuchetLib.DiscordBot;
using TrebuchetLib.ModApi;

/// <summary>
/// The Mod API push: the payload (server order, local paks left out, password only on request, UTC times, enum names),
/// the rules of the address and the key, the protected key file, the publisher against a fake web server and, when PHP
/// is installed (php on PATH or TREBUCHET_PHP), end to end against the PHP API of the ModAPI folder on a local php -S.
/// </summary>
static class ModApiChecks
{
    private const string Key = "vMuXCp5919SxafpZwUjpw0egkm3NyHLxYLB08VbvqYw-test";

    private sealed class ReversingProtector : ISecretProtector
    {
        public byte[] Protect(byte[] data) => data.Reverse().Select(x => (byte)(x ^ 0x5A)).ToArray();
        public byte[] Unprotect(byte[] data) => data.Select(x => (byte)(x ^ 0x5A)).Reverse().ToArray();
    }

    private sealed class FakeActions : IBotActions, IBotModUpdates
    {
        public int InstanceCount { get; set; } = 2;
        public List<BotServerStatus> Statuses { get; } = [];
        public event EventHandler? StatusChanged;
        public event EventHandler<IReadOnlyList<BotModVersion>>? ModVersionsChecked;
        public void RaiseStatus() => StatusChanged?.Invoke(this, EventArgs.Empty);
        public void RaiseVersions(IReadOnlyList<BotModVersion> versions) => ModVersionsChecked?.Invoke(this, versions);
        public Task<WorkshopChange?> GetChangeAsync(ulong modId, CancellationToken token) => Task.FromResult<WorkshopChange?>(null);
        public Task<IReadOnlyList<BotServerStatus>> GetStatusesAsync(CancellationToken token) => Task.FromResult<IReadOnlyList<BotServerStatus>>(Statuses.ToList());
        private static Task<BotActionResult> No() => Task.FromResult(new BotActionResult(BotActionOutcome.Failed));
        public Task<BotActionResult> PostponeAsync(int instance, int minutes, string reason, CancellationToken token) => No();
        public Task<BotActionResult> ResumeAsync(int instance, CancellationToken token) => No();
        public Task<BotActionResult> CancelAsync(int instance, CancellationToken token) => No();
        public Task<BotActionResult> RestartAsync(int instance, TimeSpan delay, string reason, CancellationToken token) => No();
        public Task<BotActionResult> StopAsync(int instance, TimeSpan delay, string reason, CancellationToken token) => No();
        public Task<BotActionResult> StartAsync(int instance, CancellationToken token) => No();
        public Task<BotActionResult> UpdateAsync(CancellationToken token) => No();
        public Task<BotActionResult> CheckUpdatesAsync(CancellationToken token) => No();
    }

    private sealed class FakeSource(ModApiServerInfo info) : IModApiSource
    {
        public ModApiServerInfo Info { get; set; } = info;
        public Task<ModApiServerInfo?> GetServerInfoAsync(int instance, CancellationToken token) => Task.FromResult<ModApiServerInfo?>(Info);
    }

    private sealed class FakeServer : HttpMessageHandler
    {
        public List<(HttpRequestMessage Request, string Body)> Requests { get; } = [];
        public Func<HttpResponseMessage> Answer { get; set; } = () => new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent("{\"ok\":true}") };
        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            var body = request.Content is null ? string.Empty : await request.Content.ReadAsStringAsync(cancellationToken);
            lock (Requests) Requests.Add((request, body));
            return Answer();
        }
        public int Count { get { lock (Requests) return Requests.Count; } }
    }

    private sealed class LogLines : ILogger
    {
        public List<string> Lines { get; } = [];
        public IDisposable? BeginScope<TState>(TState state) where TState : notnull => null;
        public bool IsEnabled(LogLevel logLevel) => true;
        public void Log<TState>(LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter)
        {
            lock (Lines) Lines.Add(formatter(state, exception) + " " + exception);
        }
    }

    private sealed class Logger<T>(LogLines lines) : ILogger<T>
    {
        public IDisposable? BeginScope<TState>(TState state) where TState : notnull => null;
        public bool IsEnabled(LogLevel logLevel) => true;
        public void Log<TState>(LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter) =>
            lines.Log(logLevel, eventId, state, exception, formatter);
    }

    public static async Task<int> Run()
    {
        var count = 0;
        void Check(bool condition, string message) { if (!condition) throw new Exception(message); count++; }

        // ---- Payload
        var utcNow = new DateTime(2026, 11, 30, 18, 0, 0, DateTimeKind.Utc);
        var info = new ModApiServerInfo(
        [
            "2886779102",
            @"D:\Steam\steamapps\workshop\content\440900\880454836\Mod.pak",
            @"C:\MyMods\Local.pak",
            "1159180273",
            "2886779102",
            "  "
        ], "Schatten und Licht", 7777, "geheim");
        var status = new BotServerStatus(0, "Schatten und Licht", BotServerState.Online, 12, 40,
            new DateTime(2026, 11, 30, 17, 0, 0, DateTimeKind.Utc), BotPendingAction.Restart, new DateTime(2026, 11, 30, 22, 0, 0, DateTimeKind.Unspecified),
            null, Countdown: true);
        var versions = new List<BotModVersion>
        {
            new(1159180273, "Second\nmod", 1764500001, 2, "https://x/p.png", true),
            new(2886779102, "First", 1764500000, 1, "", false),
            new(999, "Not in the list", 1, 1, "")
        };
        var payload = ModApiPayloadBuilder.Build("sul", info, status.Name, "54.38.92.192", false, versions, status, utcNow);
        Check(payload.Modlist.SequenceEqual(["2886779102", "880454836", "1159180273"]), "The mod list keeps the server order, workshop paths become IDs, doubles go");
        Check(payload.LocalMods == 1, "A local pak is counted, not sent");
        Check(payload.Connection.Password == string.Empty, "The password stays home without the option");
        Check(ModApiPayloadBuilder.Build("sul", info, status.Name, "54.38.92.192", true, versions, status, utcNow).Connection.Password == "geheim",
            "The password goes along with the option");
        Check(payload.Mods.Select(x => x.Id).SequenceEqual(["2886779102", "1159180273"]) && payload.Mods[1].NeedsUpdate && payload.Mods[1].Title == "Second mod",
            "Mod versions only of the list, in its order, titles cleaned");
        Check(payload.Mods[1].Preview == "https://x/p.png" && payload.Mods[0].Preview == string.Empty, "The workshop picture goes along, none stays empty");
        Check(ModApiRules.CleanPreview("http://images.steamusercontent.com/ugc/1/A/") == string.Empty
              && ModApiRules.CleanPreview("https://user:pw@images.steamusercontent.com/ugc/1/A/") == string.Empty
              && ModApiRules.CleanPreview("https://images.steamusercontent.com/ugc/" + new string('a', 600)) == string.Empty
              && ModApiRules.CleanPreview(" https://images.steamusercontent.com/ugc/1/A/ ") == "https://images.steamusercontent.com/ugc/1/A/",
            "Pictures only over https, without credentials, not too long");
        Check(payload.Status.State == "Online" && payload.Status.Pending == "Restart" && payload.Status.Countdown, "Enum names as text");
        Check(payload.Status.StartedUtc == "2026-11-30T17:00:00Z" && payload.Status.PendingAtUtc == "2026-11-30T22:00:00Z"
              && payload.Status.PausedUntilUtc is null && payload.SentUtc == "2026-11-30T18:00:00Z", "Times as UTC ISO 8601");
        var local = new DateTime(2026, 6, 1, 12, 0, 0, DateTimeKind.Local);
        Check(ModApiRules.FormatUtc(local) == local.ToUniversalTime().ToString("yyyy-MM-dd'T'HH:mm:ss'Z'"), "A local time is converted to UTC");
        var json = ModApiPayloadBuilder.ToJson(payload);
        using (var document = JsonDocument.Parse(json))
        {
            var json1 = document.RootElement;
            Check(json1.GetProperty("Version").GetInt32() == 1 && json1.GetProperty("Server").GetString() == "sul"
                  && json1.GetProperty("Connection").GetProperty("IpAddress").GetString() == "54.38.92.192"
                  && json1.GetProperty("Connection").GetProperty("Port").GetInt32() == 7777
                  && json1.GetProperty("Modlist")[0].ValueKind == JsonValueKind.String
                  && json1.GetProperty("Status").GetProperty("PausedUntilUtc").ValueKind == JsonValueKind.Null,
                "The JSON has the names and types of the contract");
        }
        Check(!json.Contains("MyMods") && !json.Contains("steamapps") && !json.Contains("geheim"), "No path and no password in the JSON");
        var stopped = ModApiPayloadBuilder.Build("sul", info with { ServerName = "" }, null, "not a host!", false, null, null, utcNow);
        Check(stopped.Status.State == "Stopped" && stopped.Status.Pending == "None" && stopped.Mods.Count == 0, "Without a status the server counts as stopped");
        Check(stopped.Name == "sul" && stopped.Connection.IpAddress == string.Empty, "Name falls back to the server ID, an invalid address is left empty");
        var longName = ModApiPayloadBuilder.Build("sul", info, new string('n', 70) + (char)1, "host.example.org", false, null, null, utcNow).Name;
        Check(longName.Length == 64 && !longName.Any(char.IsControl), "The name is one line of at most 64 characters");
        Check(ModApiRules.Clean("ab" + char.ConvertFromUtf32(0x1F600), 3) == "ab", "A surrogate pair is never cut");
        try
        {
            ModApiPayloadBuilder.Build("Bad ID", info, null, "", false, null, null, utcNow);
            Check(false, "An invalid server ID is refused");
        }
        catch (ArgumentException)
        {
            count++;
        }

        // ---- Rules
        Check(ModApiRules.TryValidatePushUrl("https://example.org/modapi/push.php", out var https, out _) && https is not null, "https is accepted");
        Check(!ModApiRules.TryValidatePushUrl("http://example.org/modapi/push.php", out _, out var plain) && plain == ModApiUrlProblem.NotHttps, "Plain http is refused");
        Check(ModApiRules.TryValidatePushUrl("http://127.0.0.1:8099/push.php", out _, out _) && ModApiRules.TryValidatePushUrl("http://localhost/push.php", out _, out _)
              && ModApiRules.TryValidatePushUrl("http://[::1]/push.php", out _, out _), "http only for this computer");
        Check(!ModApiRules.TryValidatePushUrl("https://user:pass@example.org/push.php", out _, out var credentials) && credentials == ModApiUrlProblem.Credentials, "No credentials in the address");
        Check(!ModApiRules.TryValidatePushUrl("ftp://example.org/push.php", out _, out var ftp) && ftp == ModApiUrlProblem.Invalid
              && !ModApiRules.TryValidatePushUrl("push.php", out _, out _) && !ModApiRules.TryValidatePushUrl(" ", out _, out var empty) && empty == ModApiUrlProblem.Empty,
            "Other schemes, relative and empty addresses are refused");
        Check(ModApiRules.ForLog(new Uri("https://example.org/modapi/push.php?token=secret")) == "https://example.org/modapi/push.php", "The log never shows the query");
        Check(!ModApiRules.TryNormalizeKey(new string('a', 31), out _) && ModApiRules.TryNormalizeKey(" " + new string('a', 32) + " ", out var trimmed) && trimmed.Length == 32
              && !ModApiRules.TryNormalizeKey(new string('a', 20) + " " + new string('a', 20), out _), "Keys: 32 characters at least, no spaces");
        Check(ModApiRules.IsValidServerId("sul") && ModApiRules.IsValidServerId("a_b-9") && !ModApiRules.IsValidServerId("SUL")
              && !ModApiRules.IsValidServerId(new string('a', 33)) && !ModApiRules.IsValidServerId(""), "Server IDs as the API checks them");
        Check(ModApiPublisher.Backoff(1) == TimeSpan.FromMinutes(1) && ModApiPublisher.Backoff(3) == TimeSpan.FromMinutes(4)
              && ModApiPublisher.Backoff(5) == TimeSpan.FromMinutes(10) && ModApiPublisher.Backoff(50) == TimeSpan.FromMinutes(10), "Backoff from 1 to 10 minutes");

        // ---- Key store
        var root = Path.Combine(Path.GetTempPath(), "TrebuchetModApiChecks-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        try
        {
            var keyPath = Path.Combine(root, "modapi.enhanced.key");
            var store = new ModApiKeyStore(keyPath, new ReversingProtector());
            Check(!store.HasKey && store.Load() is null, "No key at first");
            try
            {
                store.Save("too short");
                Check(false, "A wrong key is refused");
            }
            catch (ArgumentException)
            {
                count++;
            }
            store.Save(Key);
            Check(store.HasKey && store.Load() == Key, "The key comes back");
            Check(!File.ReadAllText(keyPath, Encoding.Latin1).Contains(Key[..20]), "The file holds no clear text");
            if (OperatingSystem.IsWindows())
            {
                var dpapi = new ModApiKeyStore(Path.Combine(root, "dpapi.key"));
                dpapi.Save(Key);
                Check(dpapi.Load() == Key && !File.ReadAllText(Path.Combine(root, "dpapi.key"), Encoding.Latin1).Contains(Key[..20]), "DPAPI: the file holds no clear text");
            }
            store.Delete();
            Check(!store.HasKey, "The key can be removed");

            // ---- Publisher against a fake server
            var config = ModApiConfig.CreateConfig(Path.Combine(root, "modapi.enhanced.json"));
            config.PushUrl = "https://example.org/modapi/push.php?secret=query";
            config.ServerId = "sul";
            config.PublicAddress = "54.38.92.192";
            var keys = new ModApiKeyStore(keyPath, new ReversingProtector());
            var actions = new FakeActions();
            actions.Statuses.Add(status);
            var source = new FakeSource(info);
            var server = new FakeServer();
            var lines = new LogLines();
            using (var publisher = new ModApiPublisher(config, keys, actions, source, new Logger<ModApiPublisher>(lines), server, _ => Task.FromResult("1.2.3.4")))
            {
                var result = await publisher.SendNowAsync(CancellationToken.None);
                Check(result.Outcome == ModApiPushOutcome.NoKey && server.Count == 0, "Without a key nothing is sent");
                keys.Save(Key);
                result = await publisher.SendNowAsync(CancellationToken.None);
                Check(result.Success && server.Count == 1, "Sending by hand works while automatic sending is off");
                var (request, body) = server.Requests[0];
                Check(request.Method == HttpMethod.Post && request.Headers.GetValues("X-ModAPI-Key").Single() == Key && request.Headers.Authorization is null
                      && request.Content!.Headers.ContentType!.MediaType == "application/json", "POST with X-ModAPI-Key and JSON");
                using (var sent = JsonDocument.Parse(body))
                    Check(sent.RootElement.GetProperty("Modlist").GetArrayLength() == 3 && sent.RootElement.GetProperty("Server").GetString() == "sul"
                          && sent.RootElement.GetProperty("Connection").GetProperty("IpAddress").GetString() == "54.38.92.192", "The body is the payload");
                config.PublicAddress = "";
                await publisher.SendNowAsync(CancellationToken.None);
                Check(server.Requests[^1].Body.Contains("\"1.2.3.4\""), "Without a public address the external IP is sent");

                server.Answer = () => new HttpResponseMessage(HttpStatusCode.Unauthorized) { Content = new StringContent("{\"error\":\"unauthorized\"}") };
                Check((await publisher.SendNowAsync(CancellationToken.None)).Outcome == ModApiPushOutcome.Unauthorized, "401 is a wrong key");
                server.Answer = () => new HttpResponseMessage(HttpStatusCode.BadRequest) { Content = new StringContent("{\"error\":\"invalid modlist entry\"}") };
                result = await publisher.SendNowAsync(CancellationToken.None);
                Check(result.Outcome == ModApiPushOutcome.Rejected && result.Detail == "invalid modlist entry", "400 with the reason of the API");
                server.Answer = () => new HttpResponseMessage(HttpStatusCode.RequestEntityTooLarge);
                Check((await publisher.SendNowAsync(CancellationToken.None)).Outcome == ModApiPushOutcome.TooLarge, "413 is too large");
                server.Answer = () => { var r = new HttpResponseMessage(HttpStatusCode.Found); r.Headers.Location = new Uri("https://other.example.org/"); return r; };
                var before = server.Count;
                Check((await publisher.SendNowAsync(CancellationToken.None)).Outcome == ModApiPushOutcome.Redirected && server.Count == before + 1, "A redirect is not followed");
                server.Answer = () => new HttpResponseMessage(HttpStatusCode.InternalServerError);
                result = await publisher.SendNowAsync(CancellationToken.None);
                Check(result.Outcome == ModApiPushOutcome.ServerError && result.StatusCode == 500, "500 is a server error");
                lock (lines.Lines)
                    Check(lines.Lines.Count > 0 && lines.Lines.All(x => !x.Contains(Key) && !x.Contains("secret=query")), "The log never holds the key or the query");

                config.PushUrl = "http://example.org/modapi/push.php";
                before = server.Count;
                Check((await publisher.SendNowAsync(CancellationToken.None)).Outcome == ModApiPushOutcome.InvalidUrl && server.Count == before, "Plain http is never used");
                config.PushUrl = "https://example.org/modapi/push.php";
                config.Instance = 5;
                Check((await publisher.SendNowAsync(CancellationToken.None)).Outcome == ModApiPushOutcome.InvalidInstance, "An instance that does not exist");
                config.Instance = 0;
                config.ServerId = "Bad ID";
                Check((await publisher.SendNowAsync(CancellationToken.None)).Outcome == ModApiPushOutcome.InvalidServerId, "An invalid server ID is not sent");
                config.ServerId = "sul";
            }

            // ---- Automatic pushes
            server.Answer = () => new HttpResponseMessage(HttpStatusCode.OK);
            var auto = new ModApiPublisher(config, keys, actions, source, new Logger<ModApiPublisher>(lines), server, _ => Task.FromResult("1.2.3.4"))
            {
                StartDelay = TimeSpan.FromMilliseconds(50),
                DebounceDelay = TimeSpan.FromMilliseconds(100),
                HeartbeatInterval = TimeSpan.FromSeconds(30)
            };
            var start = server.Count;
            auto.Start();
            await Task.Delay(400);
            Check(server.Count == start && auto.LastResult?.Outcome == ModApiPushOutcome.Disabled, "Switched off nothing goes out automatically");
            config.Enabled = true;
            auto.SettingsChanged();
            await WaitFor(() => server.Count == start + 1);
            Check(server.Count == start + 1, "Switched on it sends soon");
            actions.RaiseStatus();
            actions.RaiseStatus();
            actions.RaiseStatus();
            await WaitFor(() => server.Count >= start + 2);
            await Task.Delay(300);
            Check(server.Count == start + 2, "Several changes in a row are one push");
            actions.RaiseVersions([new BotModVersion(2886779102, "First v2", 1764600000, 3, "", true)]);
            await WaitFor(() => server.Count >= start + 3);
            Check(server.Count == start + 3 && server.Requests[^1].Body.Contains("First v2"), "Checked mod versions are sent");
            auto.Dispose();
            var stoppedCount = server.Count;
            actions.RaiseStatus();
            await Task.Delay(300);
            Check(server.Count == stoppedCount, "Nothing goes out after closing");

            var heartbeat = new ModApiPublisher(config, keys, actions, source, new Logger<ModApiPublisher>(lines), server, _ => Task.FromResult("1.2.3.4"))
            {
                StartDelay = TimeSpan.FromMilliseconds(10),
                HeartbeatInterval = TimeSpan.FromMilliseconds(150)
            };
            start = server.Count;
            heartbeat.Start();
            await Task.Delay(700);
            heartbeat.Dispose();
            Check(server.Count >= start + 3, "A heartbeat keeps the API fresh");

            count += await EndToEnd(root, config, keys, actions, source, lines);
        }
        finally
        {
            try { Directory.Delete(root, true); } catch (Exception) { /* a php process may still hold a file for a moment */ }
        }
        return count;
    }

    private static async Task WaitFor(Func<bool> condition)
    {
        for (var i = 0; i < 50 && !condition(); i++) await Task.Delay(50);
    }

    /// <summary>The PHP API of the repository on a local php -S. Skipped without PHP (it is no failure then).</summary>
    private static async Task<int> EndToEnd(string root, ModApiConfig config, ModApiKeyStore keys, FakeActions actions, FakeSource source, LogLines lines)
    {
        var count = 0;
        void Check(bool condition, string message) { if (!condition) throw new Exception(message); count++; }

        var api = FindApiFolder();
        var php = Environment.GetEnvironmentVariable("TREBUCHET_PHP") is { Length: > 0 } fromEnvironment ? fromEnvironment : "php";
        if (api is null || !CanRun(php))
        {
            Console.WriteLine("Mod API end to end skipped: no PHP (php on PATH or TREBUCHET_PHP) or no ModAPI folder.");
            return 0;
        }

        // A copy with its own config.php: nothing is written into the repository.
        var web = Path.Combine(root, "web");
        var data = Path.Combine(root, "data");
        Directory.CreateDirectory(Path.Combine(web, "inc"));
        File.Copy(Path.Combine(api, "index.php"), Path.Combine(web, "index.php"));
        File.Copy(Path.Combine(api, "push.php"), Path.Combine(web, "push.php"));
        File.Copy(Path.Combine(api, "inc", "common.php"), Path.Combine(web, "inc", "common.php"));
        File.Copy(Path.Combine(api, "inc", "page.php"), Path.Combine(web, "inc", "page.php"));
        var hash = Convert.ToHexStringLower(System.Security.Cryptography.SHA256.HashData(Encoding.UTF8.GetBytes(Key)));
        File.WriteAllText(Path.Combine(web, "config.php"),
            "<?php return ['keys' => ['e2e' => '" + hash + "'], 'data_dir' => '" + data.Replace('\\', '/') + "'];");

        var listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        var port = ((IPEndPoint)listener.LocalEndpoint).Port;
        listener.Stop();
        using var process = Process.Start(new ProcessStartInfo(php)
        {
            ArgumentList = { "-S", $"127.0.0.1:{port}", "-t", web },
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true
        })!;
        process.OutputDataReceived += (_, _) => { };
        process.ErrorDataReceived += (_, _) => { };
        process.BeginOutputReadLine();
        process.BeginErrorReadLine();
        try
        {
            using var http = new HttpClient { Timeout = TimeSpan.FromSeconds(10) };
            var baseUrl = $"http://127.0.0.1:{port}/";
            HttpResponseMessage? first = null;
            for (var i = 0; i < 50 && first is null; i++)
            {
                try { first = await http.GetAsync(baseUrl + "index.php?server=e2e"); }
                catch (HttpRequestException) { await Task.Delay(100); }
            }
            Check(first is { StatusCode: HttpStatusCode.NotFound }, "End to end: no data before the first push");

            config.PushUrl = baseUrl + "push.php";
            config.ServerId = "e2e";
            config.PublicAddress = "54.38.92.192";
            config.SendPassword = false;
            using var publisher = new ModApiPublisher(config, keys, actions, source, new Logger<ModApiPublisher>(lines), externalIp: _ => Task.FromResult(""));
            var result = await publisher.SendNowAsync(CancellationToken.None);
            Check(result.Success && result.StatusCode == 200, $"End to end: the push is accepted ({result.Outcome} {result.StatusCode} {result.Detail})");
            var text = await http.GetStringAsync(baseUrl + "index.php?server=e2e");
            using (var document = JsonDocument.Parse(text))
            {
                var r = document.RootElement;
                Check(r.GetProperty("Modlist").EnumerateArray().Select(x => x.GetString()).SequenceEqual(["2886779102", "880454836", "1159180273"]),
                    "End to end: the players read the mod list in server order");
                var connection = r.GetProperty("ClientConnections")[0];
                Check(connection.GetProperty("IpAddress").GetString() == "54.38.92.192" && connection.GetProperty("Port").GetInt32() == 7777
                      && connection.GetProperty("Password").GetString() == "" && connection.GetProperty("Name").GetString() == "Schatten und Licht",
                    "End to end: the connection of the sync format, without the password");
                Check(r.GetProperty("Status").GetProperty("State").GetString() == "Online" && !r.GetProperty("Stale").GetBoolean()
                      && r.GetProperty("LocalMods").GetInt32() == 1, "End to end: state, local mods, fresh");
            }
            keys.Save("x" + Key);
            Check((await publisher.SendNowAsync(CancellationToken.None)).Outcome == ModApiPushOutcome.Unauthorized, "End to end: a wrong key is refused");
            keys.Save(Key);
            source.Info = source.Info with { ModList = ["../../etc/passwd.pak", "1159180273"] };
            Check((await publisher.SendNowAsync(CancellationToken.None)).Success, "End to end: a local pak alone is no reason to refuse");
            using (var document = JsonDocument.Parse(await http.GetStringAsync(baseUrl + "index.php?server=e2e")))
                Check(document.RootElement.GetProperty("Modlist").GetArrayLength() == 1 && !document.RootElement.ToString().Contains("passwd"),
                    "End to end: no path reaches the API");
        }
        finally
        {
            try { if (!process.HasExited) process.Kill(true); } catch (Exception) { /* gone already */ }
            process.WaitForExit(5000);
        }
        return count;
    }

    private static string? FindApiFolder()
    {
        for (var folder = new DirectoryInfo(AppContext.BaseDirectory); folder is not null; folder = folder.Parent)
        {
            var candidate = Path.Combine(folder.FullName, "ModAPI");
            if (File.Exists(Path.Combine(candidate, "push.php"))) return candidate;
        }
        return null;
    }

    private static bool CanRun(string php)
    {
        try
        {
            using var process = Process.Start(new ProcessStartInfo(php, "-v") { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true });
            if (process is null) return false;
            process.StandardOutput.ReadToEnd();
            return process.WaitForExit(10000) && process.ExitCode == 0;
        }
        catch (Exception)
        {
            return false;
        }
    }
}
