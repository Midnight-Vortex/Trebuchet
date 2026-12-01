# Mod API

A small PHP API (PHP 7.4 or newer, no database, no extensions beyond the default ones) between Trebuchet and the players' launchers:

- **Trebuchet** (server side, *Settings → Mod API*) pushes the mod list of one server instance in server order, the mod versions and the state of the server to `push.php`, with a secret key.
- **Players' launchers** (Slingshot, or anything that reads Trebuchet's sync format) read `index.php?server=<id>` before every start.

## Files

| File | Purpose |
|---|---|
| `index.php` | GET, public: the last state of a server (JSON for launchers, the status page for browsers) |
| `push.php` | POST, needs the key in `X-ModAPI-Key`: Trebuchet sends the state |
| `inc/common.php` | shared code, not reachable on its own |
| `inc/page.php` | the status page (HTML), not reachable on its own |
| `config.example.php` | template of `config.php` (never commit `config.php`) |
| `data/` | default place of the stored states (better outside the web root, see below) |
| `tools/genkey.php` | command line: creates a key and the line for `config.php` |
| `tools/selftest.php` | command line: checks an installation from the outside |

## Setup

1. Upload the folder, e.g. to `/modapi/` of your web site.
2. Create a key for each server (on any computer with PHP, or on the web server over SSH):

   ```
   php tools/genkey.php sul
   ```

   It prints the key (for Trebuchet, shown only once) and a line like `'sul' => '<sha-256>',` for `config.php`. Only the hash is stored on the web server.
3. Copy `config.example.php` to `config.php` and fill in:
   - `keys`: server ID => SHA-256 of its key. One key per server. IDs: `a-z`, `0-9`, `_`, `-`, at most 32 characters.
   - `data_dir`: where the states are stored. **Best outside the web root** (e.g. `/var/lib/modapi`); the web server user needs write access.
   - `stale_after` (180 s), `max_body` (256 KB), `max_mods` (1000).
4. Protect the private folders:
   - **Apache**: the `.htaccess` files in `data/`, `inc/` and `tools/` deny access (needs `AllowOverride` for them to work).
   - **nginx** ignores `.htaccess`. Add to the `server` block:

     ```nginx
     location ~ ^/modapi/(data|inc|tools)/ { deny all; return 404; }
     location = /modapi/config.php { deny all; return 404; }
     ```

   `config.php` and `inc/common.php` print nothing even when requested directly, and the tools only run on the command line, but `data/*.json` would be served as files without protection (or keep `data_dir` outside the web root).
5. PHP errors are never shown to clients (`display_errors` is switched off by the API); they go to the error log of the web server.
6. HTTPS is required: Trebuchet refuses to send the key over plain http (except to localhost).

## Trebuchet

*Settings → Mod API (players' launchers)*:

- **Push address**: `https://<host>/modapi/push.php`
- **API key**: the key from `genkey.php`
- **Server instance**: the instance whose mod list is published (0 is the first one)
- **Server ID**: the ID used in `config.php`
- **Public address**: IP or host name players connect to (empty: the external IP of the server computer)
- **Send the server password**: off by default, the API is public
- Switch on **Send to the Mod API** and press **Send now** to see the answer.

## Slingshot

Set `source_url` to `https://<host>/modapi/?server=<id>` (with only one server in `config.php`, `?server=` may be left out).

## The API

### POST push.php

Headers: `X-ModAPI-Key: <key>` (not `Authorization`, which PHP under CGI/FastCGI often drops), `Content-Type: application/json`.

```json
{
  "Version": 1,
  "Server": "sul",
  "Name": "Schatten und Licht",
  "Connection": { "IpAddress": "54.38.92.192", "Port": 7777, "Password": "" },
  "Modlist": ["2886779102", "880454836"],
  "LocalMods": 0,
  "Mods": [ { "Id": "2886779102", "Title": "…", "TimeUpdated": 1764500000, "NeedsUpdate": false,
              "Preview": "https://images.steamusercontent.com/ugc/…/" } ],
  "Status": { "State": "Online", "Players": 12, "MaxPlayers": 40, "StartedUtc": "2026-11-30T17:00:00Z",
              "Pending": "Restart", "PendingAtUtc": "2026-11-30T22:00:00Z", "PausedUntilUtc": null, "Countdown": false },
  "SentUtc": "2026-11-30T18:00:00Z"
}
```

Answers: `200 {"ok":true}`, `400 {"error":"<short reason>"}` (the input is never echoed), `401` wrong or missing key (or a key of another server ID), `405` not POST, `413` larger than `max_body`, `500` storage not writable or `config.php` missing.

Rules: `Server` must be the ID of the key; `Modlist` only Workshop IDs (`^[0-9]{1,20}$`) as text, in server order; `Preview` (optional, at most 512 characters) is the workshop picture of the mod and is kept only when it is an https address on Steam's image servers (`images.steamusercontent.com`, `steamuserimages-a.akamaihd.net`, `*.steamstatic.com`), otherwise it is stored empty without failing the push; `State` ∈ Stopped, Starting, Online, Stopping, Crashed; `Pending` ∈ None, Restart, Stop, Update; times UTC (`…Z`) or null; Name ≤ 64, Title ≤ 128 characters; `IpAddress` an IP or host name (or empty: then no connection is published); Port 1–65535.

### GET index.php?server=sul

```json
{
  "Modlist": ["2886779102", "880454836"],
  "ClientConnections": [ { "Name": "Schatten und Licht", "IpAddress": "54.38.92.192", "Port": 7777, "Password": "" } ],
  "Server": "sul", "Name": "Schatten und Licht",
  "LocalMods": 0,
  "Mods": [ … ],
  "Status": { "State": "Online", … },
  "UpdatedUtc": "2026-11-30T18:00:01Z",
  "ModlistChangedUtc": "2026-11-29T10:12:00Z",
  "Stale": false
}
```

- `Stale`: no push for longer than `stale_after`; then `Status.State` is `Unknown` and the mod list is still delivered.
- `ModlistChangedUtc` changes only when the mod list changes; `UpdatedUtc` is the time of the last push (clock of the web server).
- `404 {"error":"no data"}` before the first push; without `server` and several servers: `400` with the list of IDs;
  no valid entry under `keys` in `config.php`: `503 {"error":"no server configured"}`.
- Headers: `ETag` (`If-None-Match` gives `304`), `Cache-Control: no-cache`, `Access-Control-Allow-Origin: *`, `X-Content-Type-Options: nosniff`, `Vary: Accept`.

### Status page

The same address opened in a browser shows a status page instead of the JSON: the state of the server (players, uptime, planned restart, countdown, address), the mod list in server order with the workshop picture of each mod (64×64) and links to the workshop, the date of each mod's workshop version and a mark on mods the server has not updated yet, and when Trebuchet last reported. With several servers and no `server` in the address it shows all of them to choose from.

- Which one is sent: a request whose `Accept` header names `text/html` (every browser) gets the page, everything else the JSON. `?format=json` or `?format=html` decides explicitly. Launchers (Slingshot, Trebuchet's sync) send no `text/html` and keep getting JSON.
- As long as `config.php` has no valid entry under `keys`, the page says why: the line is still commented out, the key
  itself was entered instead of its hash, the hash is not 64 characters of 0-9 and a-f, the server ID is not valid, or
  the entry stands outside of `'keys' => [ ... ]`. It never shows a value of `config.php`. An edited `config.php` counts
  at once, also where OPcache keeps compiled files (the API invalidates it when it changed). If an upload of the other
  files seems to change nothing, OPcache of the host may hold them: restart PHP in the hosting panel.
- The page refreshes itself every minute and runs no script. From other hosts it loads only the mod pictures, straight from Steam's image servers (scaled down by Steam, a few KB each), and what `logo_url` or `extra_css` name. Each visitor's browser thus contacts Steam (its IP address goes there, no referrer): mention it in the privacy notice of your site, or switch the pictures off with `show_thumbnails`. Older Trebuchet versions send no pictures; the page then shows none. It never shows the server password.
- Settings in `config.php`: `language` (`de`, `en`), `timezone`, `page_title`, `logo_url`, `extra_css` (for example the stylesheet of your site that brings the fonts Cinzel and EB Garamond; without it the page uses Palatino or Georgia), `show_address`, `show_thumbnails` (`true` by default; `false`: no mod pictures, nothing is loaded from Steam).

## Test with curl

```
curl -i -X POST https://<host>/modapi/push.php -H "X-ModAPI-Key: <key>" -H "Content-Type: application/json" --data @push.json
curl -i "https://<host>/modapi/?server=sul"
```

## Self test

Add a test server to `config.php` (`php tools/genkey.php selftest`), then from any computer with PHP:

```
php tools/selftest.php https://<host>/modapi/ <selftest-key> selftest
```

Options: `--server2=selftest2 --key2=<key>` (two servers), `--stale=<stale_after>` (waits that long, only for small values), `--max-body=<bytes>`. Test IDs must start with `selftest`, so nothing productive is overwritten. Remove the test keys from `config.php` afterwards. The exit code is the number of failed checks.

Locally: `php -S 127.0.0.1:8099 -t ModAPI` with a `config.php` whose `data_dir` lies outside the folder (`php -S` ignores `.htaccess`).
