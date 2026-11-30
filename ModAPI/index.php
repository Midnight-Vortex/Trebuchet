<?php
// GET: the last state a server pushed, public. Players' launchers (Slingshot) read the mod list from here as JSON;
// a browser gets the status page (inc/page.php) at the same address.
define('MODAPI', 1);
require __DIR__ . '/inc/common.php';
require __DIR__ . '/inc/page.php';

$method = $_SERVER['REQUEST_METHOD'] ?? '';
if ($method !== 'GET' && $method !== 'HEAD') {
    modapi_send(405, ['error' => 'method not allowed'], ['Allow: GET, HEAD']);
}
$cors = ['Access-Control-Allow-Origin: *', 'Vary: Accept'];
$config = modapi_config();
// A browser (text/html in Accept) gets the page, everything else the JSON; ?format=json or ?format=html decides.
$html = modapi_wants_html();
$texts = modapi_texts($config);

// No valid server in config.php: nothing can have been pushed, the page says what is wrong with the entries.
if (count($config['keys']) === 0) {
    if ($html) {
        modapi_page_setup($config, $method);
    }
    modapi_send(503, ['error' => 'no server configured'], $cors);
}

$server = isset($_GET['server']) ? $_GET['server'] : null;
if ($server === null || $server === '') {
    $ids = array_keys($config['keys']);
    if (count($ids) !== 1) {
        if ($html) {
            modapi_page_overview($config, $ids, $method);
        }
        modapi_send(400, ['error' => 'server required', 'servers' => $ids], $cors);
    }
    $server = $ids[0];
}
if (!is_string($server) || !preg_match(MODAPI_ID_PATTERN, $server)) {
    if ($html) {
        modapi_page_message($config, 400, $texts['bad_server_title'], $texts['bad_server'], $method);
    }
    modapi_send(400, ['error' => 'invalid server'], $cors);
}

$data = modapi_read($config, $server);
if ($data === null || !isset($data['Modlist'], $data['Status'], $data['Connection'])) {
    if ($html) {
        modapi_page_message($config, 404, $texts['no_data_title'], $texts['no_data'], $method);
    }
    modapi_send(404, ['error' => 'no data'], $cors);
}

$stale = !isset($data['UpdatedUnix']) || time() - (int)$data['UpdatedUnix'] > $config['stale_after'];
$status = $data['Status'];
if ($stale) {
    // The mod list stays valid, the state is not known any more.
    $status['State'] = 'Unknown';
}
if ($html) {
    modapi_page_server($config, $server, $data, $stale, $status, $method, count($config['keys']) > 1);
}
$connection = $data['Connection'];
$connections = [];
if (isset($connection['IpAddress']) && $connection['IpAddress'] !== '') {
    $connections[] = [
        'Name' => $data['Name'],
        'IpAddress' => $connection['IpAddress'],
        'Port' => $connection['Port'],
        'Password' => $connection['Password'],
    ];
}
$out = [
    'Modlist' => $data['Modlist'],
    'ClientConnections' => $connections,
    'Server' => $server,
    'Name' => $data['Name'],
    'LocalMods' => $data['LocalMods'],
    'Mods' => $data['Mods'],
    'Status' => $status,
    'UpdatedUtc' => $data['UpdatedUtc'],
    'ModlistChangedUtc' => $data['ModlistChangedUtc'],
    'Stale' => $stale,
];
$body = json_encode($out, MODAPI_JSON);
if ($body === false) {
    modapi_fail(500, 'internal');
}
$etag = '"' . substr(hash('sha256', $body), 0, 32) . '"';
$headers = array_merge($cors, ['ETag: ' . $etag]);
$match = isset($_SERVER['HTTP_IF_NONE_MATCH']) ? $_SERVER['HTTP_IF_NONE_MATCH'] : '';
if ($match !== '') {
    foreach (explode(',', $match) as $candidate) {
        $candidate = trim($candidate);
        if (strpos($candidate, 'W/') === 0) {
            $candidate = substr($candidate, 2);
        }
        if ($candidate === $etag || $candidate === '*') {
            http_response_code(304);
            header('Cache-Control: no-cache');
            header('X-Content-Type-Options: nosniff');
            foreach ($headers as $line) {
                header($line);
            }
            exit;
        }
    }
}
http_response_code(200);
header('Content-Type: application/json; charset=utf-8');
header('Cache-Control: no-cache');
header('X-Content-Type-Options: nosniff');
foreach ($headers as $line) {
    header($line);
}
if ($method === 'GET') {
    echo $body;
}
