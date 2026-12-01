<?php
// Checks a Mod API installation from the outside. Command line only, changes nothing but its own test servers:
//   php tools/selftest.php <api-url> <key> [server-id] [--server2=<id> --key2=<key>] [--stale=<seconds>] [--max-body=<bytes>]
// <api-url> is the folder of the API, e.g. https://example.org/modapi/. The server IDs must start with "selftest" and
// have their key in config.php (php tools/genkey.php selftest). --stale: the stale_after of config.php, when it is
// small enough to wait for (e.g. 3). Exit code: number of failed checks.
if (PHP_SAPI !== 'cli') {
    http_response_code(404);
    exit;
}

$positional = [];
$options = ['server2' => null, 'key2' => null, 'stale' => null, 'max-body' => 262144];
foreach (array_slice($argv, 1) as $arg) {
    if (preg_match('/^--([a-z0-9-]+)=(.*)$/', $arg, $m) && array_key_exists($m[1], $options)) {
        $options[$m[1]] = $m[2];
    } else {
        $positional[] = $arg;
    }
}
if (count($positional) < 2) {
    fwrite(STDERR, "Usage: php tools/selftest.php <api-url> <key> [server-id] [--server2=<id> --key2=<key>] [--stale=<seconds>] [--max-body=<bytes>]\n");
    exit(2);
}
$base = rtrim($positional[0], '/') . '/';
$key = $positional[1];
$server = isset($positional[2]) ? $positional[2] : 'selftest';
foreach ([$server, $options['server2']] as $id) {
    if ($id !== null && strpos($id, 'selftest') !== 0) {
        fwrite(STDERR, "Test server IDs must start with \"selftest\": nothing productive is overwritten.\n");
        exit(2);
    }
}

$failed = 0;
$passed = 0;
function check($condition, $text)
{
    global $failed, $passed;
    if ($condition) {
        $passed++;
        echo "  ok    " . $text . "\n";
    } else {
        $failed++;
        echo "  FAIL  " . $text . "\n";
    }
}

/** One request without following redirects: [status, headers (lower-case names), body]. */
function request($method, $url, $body = null, $headers = [])
{
    $lines = [];
    foreach ($headers as $name => $value) {
        $lines[] = $name . ': ' . $value;
    }
    if ($body !== null) {
        $lines[] = 'Content-Type: application/json';
    }
    $context = stream_context_create(['http' => [
        'method' => $method,
        'header' => implode("\r\n", $lines),
        'content' => $body === null ? '' : $body,
        'ignore_errors' => true,
        'follow_location' => 0,
        'timeout' => 15,
        'protocol_version' => 1.1,
    ]]);
    $response = @file_get_contents($url, false, $context);
    $raw = function_exists('http_get_last_response_headers') ? http_get_last_response_headers() : (array_key_exists('http_response_header', get_defined_vars()) ? get_defined_vars()['http_response_header'] : []);
    $status = 0;
    $out = [];
    foreach ((array)$raw as $line) {
        if (preg_match('#^HTTP/\S+\s+(\d{3})#', $line, $m)) {
            $status = (int)$m[1];
            $out = [];
        } elseif (strpos($line, ':') !== false) {
            list($name, $value) = explode(':', $line, 2);
            $out[strtolower(trim($name))] = trim($value);
        }
    }
    return [$status, $out, $response === false ? '' : $response];
}

function push($base, $key, $payload)
{
    $headers = $key === null ? [] : ['X-ModAPI-Key' => $key];
    return request('POST', $base . 'push.php', is_string($payload) ? $payload : json_encode($payload, JSON_UNESCAPED_SLASHES), $headers);
}

function get($base, $server, $headers = [])
{
    return request('GET', $base . 'index.php' . ($server === null ? '' : '?server=' . rawurlencode($server)), null, $headers);
}

function payload($server, $modlist, $players = 3)
{
    return [
        'Version' => 1,
        'Server' => $server,
        'Name' => 'Selftest ' . $server,
        'Connection' => ['IpAddress' => '127.0.0.1', 'Port' => 7777, 'Password' => ''],
        'Modlist' => $modlist,
        'LocalMods' => 1,
        'Mods' => [['Id' => $modlist[0], 'Title' => 'Test mod', 'TimeUpdated' => 1764500000, 'NeedsUpdate' => false]],
        'Status' => ['State' => 'Online', 'Players' => $players, 'MaxPlayers' => 40, 'StartedUtc' => '2026-11-30T17:00:00Z',
            'Pending' => 'Restart', 'PendingAtUtc' => '2026-11-30T22:00:00.1234567Z', 'PausedUntilUtc' => null, 'Countdown' => false],
        'SentUtc' => gmdate('Y-m-d\TH:i:s\Z'),
    ];
}

function with($payload, $path, $value)
{
    $target = &$payload;
    $parts = explode('.', $path);
    $last = array_pop($parts);
    foreach ($parts as $part) {
        $target = &$target[$part];
    }
    if ($value === '__unset__') {
        unset($target[$last]);
    } else {
        $target[$last] = $value;
    }
    return $payload;
}

$listA = ['2886779102', '880454836', '1159180273'];
$listB = ['880454836', '2886779102'];

echo "Methods\n";
list($code, $h) = request('GET', $base . 'push.php');
check($code === 405 && isset($h['allow']) && $h['allow'] === 'POST', 'GET push.php: 405, Allow: POST');
list($code) = request('POST', $base . 'index.php', '{}');
check($code === 405, 'POST index.php: 405');

echo "Keys\n";
list($code) = push($base, null, payload($server, $listA));
check($code === 401, 'no key: 401');
list($code) = push($base, rtrim(strtr(base64_encode(random_bytes(32)), '+/', '-_'), '='), payload($server, $listA));
check($code === 401, 'wrong key: 401');
list($code) = push($base, 'short', payload($server, $listA));
check($code === 401, 'short key: 401');

echo "Invalid pushes\n";
$bad = [
    'broken json' => '{"Version":1,',
    'a list instead of an object' => '[]',
    'version 2' => with(payload($server, $listA), 'Version', 2),
    'server of another key' => with(payload($server, $listA), 'Server', 'selftest-other'),
    'invalid server id' => with(payload($server, $listA), 'Server', 'Bad Server'),
    'mod id with letters' => payload($server, ['2886779102', 'abc']),
    'path in the mod list' => payload($server, ['C:\\Mods\\SecretFolder\\x.pak']),
    'number in the mod list' => with(payload($server, $listA), 'Modlist', [2886779102]),
    'unknown state' => with(payload($server, $listA), 'Status.State', 'Exploded'),
    'unknown pending' => with(payload($server, $listA), 'Status.Pending', 'Later'),
    'port 0' => with(payload($server, $listA), 'Connection.Port', 0),
    'port 70000' => with(payload($server, $listA), 'Connection.Port', 70000),
    'address with spaces' => with(payload($server, $listA), 'Connection.IpAddress', 'not a host'),
    'name of 65 characters' => with(payload($server, $listA), 'Name', str_repeat('n', 65)),
    'name with a line break' => with(payload($server, $listA), 'Name', "a\nb"),
    'title of 129 characters' => with(payload($server, $listA), 'Mods', [['Id' => '1', 'Title' => str_repeat('t', 129), 'TimeUpdated' => 0, 'NeedsUpdate' => false]]),
    'picture that is no text' => with(payload($server, $listA), 'Mods', [['Id' => '1', 'Title' => 't', 'TimeUpdated' => 0, 'NeedsUpdate' => false, 'Preview' => 5]]),
    'time that is no UTC time' => with(payload($server, $listA), 'Status.StartedUtc', 'yesterday'),
    'missing status' => with(payload($server, $listA), 'Status', '__unset__'),
];
foreach ($bad as $name => $body) {
    list($code, , $text) = push($base, $key, $body);
    check($code === 400 && strpos($text, 'SecretFolder') === false && strpos($text, 'Exploded') === false, $name . ': 400 without echo');
}
$maxBody = (int)$options['max-body'];
list($code) = push($base, $key, '{"Name":"' . str_repeat('x', $maxBody + 1) . '"}');
check($code === 413, 'larger than max_body: 413');

echo "Push and read\n";
list($code, , $text) = push($base, $key, payload($server, $listA));
check($code === 200 && json_decode($text, true) === ['ok' => true], 'valid push: 200 {"ok":true}');
list($code, $h, $text) = get($base, $server);
$data = json_decode($text, true);
check($code === 200 && is_array($data), 'GET: 200 with JSON');
check(isset($h['content-type']) && stripos($h['content-type'], 'application/json') === 0, 'Content-Type application/json');
check(isset($h['cache-control']) && $h['cache-control'] === 'no-cache', 'Cache-Control: no-cache');
check(isset($h['x-content-type-options']) && $h['x-content-type-options'] === 'nosniff', 'X-Content-Type-Options: nosniff');
check(isset($h['access-control-allow-origin']) && $h['access-control-allow-origin'] === '*', 'Access-Control-Allow-Origin: *');
check(isset($data['Modlist']) && $data['Modlist'] === $listA, 'the mod list in server order');
check(isset($data['ClientConnections'][0]) && $data['ClientConnections'][0] === ['Name' => 'Selftest ' . $server, 'IpAddress' => '127.0.0.1', 'Port' => 7777, 'Password' => ''], 'ClientConnections of the sync format');
check(isset($data['Server'], $data['Stale'], $data['LocalMods']) && $data['Server'] === $server && $data['Stale'] === false && $data['LocalMods'] === 1, 'Server, LocalMods, Stale false');
check(isset($data['Status']) && $data['Status']['State'] === 'Online' && $data['Status']['PendingAtUtc'] === '2026-11-30T22:00:00Z' && $data['Status']['PausedUntilUtc'] === null, 'status with times in UTC');
check(isset($data['Mods'][0]) && $data['Mods'][0]['Id'] === $listA[0] && $data['Mods'][0]['TimeUpdated'] === 1764500000, 'mod versions');
check(strpos($text, '\\/') === false, 'slashes not escaped');
$etag = isset($h['etag']) ? $h['etag'] : '';
check($etag !== '', 'ETag sent');
list($code, , $text) = get($base, $server, ['If-None-Match' => $etag]);
check($code === 304 && $text === '', 'If-None-Match with the ETag: 304 without body');
list($code) = get($base, $server, ['If-None-Match' => '"other"']);
check($code === 200, 'If-None-Match with another ETag: 200');
list($code, , $text) = request('HEAD', $base . 'index.php?server=' . rawurlencode($server));
check($code === 200 && $text === '', 'HEAD: 200 without body');
list($code) = get($base, 'Bad!');
check($code === 400, 'invalid server parameter: 400');
list($code, , $text) = get($base, 'selftest-never-pushed');
check($code === 404 && json_decode($text, true) === ['error' => 'no data'], 'server without data: 404 {"error":"no data"}');

echo "Mod list changes\n";
$firstChange = $data['ModlistChangedUtc'];
$firstUpdate = $data['UpdatedUtc'];
sleep(2);
list($code) = push($base, $key, with(payload($server, $listA, 5), 'Connection', ['IpAddress' => '127.0.0.1', 'Port' => 7777]));
list(, $h2, $text) = get($base, $server);
$data = json_decode($text, true);
check($code === 200 && $data['ModlistChangedUtc'] === $firstChange && $data['UpdatedUtc'] !== $firstUpdate, 'same list: ModlistChangedUtc stays, UpdatedUtc moves (password may be left out)');
check(isset($h2['etag']) && $h2['etag'] !== $etag, 'new state: new ETag');
list($code) = push($base, $key, payload($server, $listB));
list(, , $text) = get($base, $server);
$data = json_decode($text, true);
check($code === 200 && $data['Modlist'] === $listB && $data['ModlistChangedUtc'] !== $firstChange, 'changed list: ModlistChangedUtc moves');

echo "Status page\n";
$browser = ['Accept' => 'text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8'];
list($code, $h, $text) = get($base, $server, $browser);
check($code === 200 && isset($h['content-type']) && stripos($h['content-type'], 'text/html') === 0, 'a browser (Accept text/html) gets the page');
check(strpos($text, '<!DOCTYPE html>') === 0 && strpos($text, 'Selftest ' . $server) !== false, 'the page names the server');
check(strpos($text, 'filedetails/?id=' . $listB[0]) !== false, 'the page links the mods to the workshop');
check(isset($h['content-security-policy']) && strpos($h['content-security-policy'], "default-src 'none'") !== false && stripos($text, '<script') === false, 'CSP and no script');
check(isset($h['vary']) && stripos($h['vary'], 'accept') !== false, 'page: Vary: Accept');
list($code, $h, $text) = request('GET', $base . 'index.php?server=' . $server . '&format=json', null, $browser);
check($code === 200 && is_array(json_decode($text, true)) && isset($h['vary']), '?format=json wins over a browser, JSON with Vary');
list($code, $h) = request('GET', $base . 'index.php?server=' . $server . '&format=html');
check($code === 200 && stripos(isset($h['content-type']) ? $h['content-type'] : '', 'text/html') === 0, '?format=html without Accept: the page');
list($code, $h) = get($base, $server, ['Accept' => '*/*']);
check($code === 200 && stripos(isset($h['content-type']) ? $h['content-type'] : '', 'application/json') === 0, 'Accept */* (launchers): JSON');
$tricky = payload($server, $listB);
$tricky['Mods'][0]['Title'] = '<b>x</b> & "q"';
$tricky['Connection']['Password'] = 'geheim-selftest';
list($code) = push($base, $key, $tricky);
list(, , $text) = get($base, $server, $browser);
check($code === 200 && strpos($text, '<b>x</b>') === false && strpos($text, '&lt;b&gt;x&lt;/b&gt; &amp; &quot;q&quot;') !== false, 'titles are escaped on the page');
check(strpos($text, 'geheim-selftest') === false, 'the password is never on the page');
$steam = 'https://images.steamusercontent.com/ugc/1/SELFTEST/';
list($code) = push($base, $key, with(payload($server, $listB), 'Mods.0.Preview', $steam));
list(, , $text) = get($base, $server);
$data = json_decode($text, true);
list(, , $page) = get($base, $server, $browser);
check($code === 200 && isset($data['Mods'][0]['Preview']) && $data['Mods'][0]['Preview'] === $steam, 'a picture on Steam is kept');
check(strpos($page, '<img class="thumb" src="' . $steam . '?imw=128&amp;imh=128') !== false, 'the page shows it, scaled by Steam');
list($code) = push($base, $key, with(payload($server, $listB), 'Mods.0.Preview', 'https://example.com/selftest.png'));
list(, , $text) = get($base, $server);
$data = json_decode($text, true);
list(, , $page) = get($base, $server, $browser);
check($code === 200 && isset($data['Mods'][0]['Preview']) && $data['Mods'][0]['Preview'] === '' && strpos($page, '<img class="thumb"') === false, 'a picture elsewhere is dropped, the push still counts');
list($code) = push($base, $key, payload($server, $listB));
check($code === 200, 'back to the plain state');
list($code, , $text) = get($base, 'selftest-never-pushed', $browser);
check($code === 404 && strpos($text, '<!DOCTYPE html>') === 0, 'server without data: page with 404');
list($code, , $text) = get($base, 'Bad!', $browser);
check($code === 400 && strpos($text, 'Bad!') === false, 'invalid server: page with 400, the input not echoed');

if ($options['server2'] !== null && $options['key2'] !== null) {
    echo "Two servers\n";
    $server2 = $options['server2'];
    list($code) = push($base, $options['key2'], payload($server2, $listA));
    check($code === 200, 'second server: 200');
    list($code) = push($base, $options['key2'], payload($server, $listA));
    check($code === 400, 'key of the second server for the first: 400');
    list(, , $one) = get($base, $server);
    list(, , $two) = get($base, $server2);
    $one = json_decode($one, true);
    $two = json_decode($two, true);
    check($one['Modlist'] === $listB && $two['Modlist'] === $listA, 'each server keeps its own list');
    list($code, , $text) = get($base, null);
    $list = json_decode($text, true);
    check($code === 400 && isset($list['servers']) && in_array($server, $list['servers'], true) && in_array($server2, $list['servers'], true), 'without server and several servers: 400 with the IDs');
    list($code, , $text) = get($base, null, ['Accept' => 'text/html']);
    check($code === 200 && strpos($text, 'Selftest ' . $server) !== false && strpos($text, 'Selftest ' . $server2) !== false, 'browser without server and several servers: a page to choose');
}

if ($options['stale'] !== null) {
    echo "Stale\n";
    sleep((int)$options['stale'] + 2);
    list($code, , $text) = get($base, $server);
    $data = json_decode($text, true);
    check($code === 200 && $data['Stale'] === true && $data['Status']['State'] === 'Unknown' && $data['Modlist'] === $listB, 'no push for longer than stale_after: Stale, State Unknown, list still there');
    list($code) = push($base, $key, payload($server, $listB));
    list(, , $text) = get($base, $server);
    $data = json_decode($text, true);
    check($data['Stale'] === false && $data['Status']['State'] === 'Online', 'the next push makes it fresh again');
}

echo "Nothing private over HTTP\n";
list($code, , $text) = request('GET', $base . 'data/' . $server . '.json');
check(!($code === 200 && strpos($text, 'Modlist') !== false), 'data/' . $server . '.json is not served');
list($code, , $text) = request('GET', $base . 'inc/common.php');
check($code !== 200 || trim($text) === '', 'inc/common.php shows nothing');
list($code, , $text) = request('GET', $base . 'config.php');
check(trim($text) === '' || $code === 403 || $code === 404, 'config.php shows nothing');
list($code, , $text) = request('GET', $base . 'tools/genkey.php');
check($code !== 200 || trim($text) === '', 'tools/genkey.php does nothing over HTTP');

echo "\n" . $passed . " passed, " . $failed . " failed\n";
exit($failed);
