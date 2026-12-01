<?php
// POST: Trebuchet sends the state of its server. Needs the key of that server in the header X-ModAPI-Key.
define('MODAPI', 1);
require __DIR__ . '/inc/common.php';

if (($_SERVER['REQUEST_METHOD'] ?? '') !== 'POST') {
    modapi_send(405, ['error' => 'method not allowed'], ['Allow: POST']);
}
$config = modapi_config();

// Too large is refused before anything is read.
$length = isset($_SERVER['CONTENT_LENGTH']) ? (int)$_SERVER['CONTENT_LENGTH'] : 0;
if ($length > $config['max_body']) {
    modapi_fail(413, 'too large');
}

$server = modapi_authenticate($config);
if ($server === null) {
    modapi_fail(401, 'unauthorized');
}

$raw = file_get_contents('php://input', false, null, 0, $config['max_body'] + 1);
if ($raw === false) {
    modapi_fail(400, 'no body');
}
if (strlen($raw) > $config['max_body']) {
    modapi_fail(413, 'too large');
}
$in = json_decode($raw, false, 16);
if (!($in instanceof stdClass)) {
    modapi_fail(400, 'invalid json');
}

/** Ends with 400 and a short reason; the input is never echoed. */
function modapi_bad($reason)
{
    modapi_fail(400, $reason);
}

function modapi_field($object, $name, $required = true)
{
    if (!property_exists($object, $name)) {
        if ($required) {
            modapi_bad('missing ' . $name);
        }
        return null;
    }
    return $object->$name;
}

if (modapi_field($in, 'Version') !== 1) {
    modapi_bad('unsupported version');
}
$id = modapi_field($in, 'Server');
if (!is_string($id) || !preg_match(MODAPI_ID_PATTERN, $id)) {
    modapi_bad('invalid server');
}
if ($id !== $server) {
    modapi_bad('server does not match the key');
}
$name = modapi_text(modapi_field($in, 'Name'), 64);
if ($name === false) {
    modapi_bad('invalid name');
}

$connection = modapi_field($in, 'Connection');
if (!($connection instanceof stdClass)) {
    modapi_bad('invalid connection');
}
$ip = modapi_host(modapi_field($connection, 'IpAddress'));
if ($ip === false) {
    modapi_bad('invalid address');
}
$port = modapi_int(modapi_field($connection, 'Port'), 1, 65535);
if ($port === false) {
    modapi_bad('invalid port');
}
$password = modapi_field($connection, 'Password', false);
$password = $password === null ? '' : modapi_text($password, 64);
if ($password === false) {
    modapi_bad('invalid password');
}

$modlist = modapi_field($in, 'Modlist');
if (!is_array($modlist) || count($modlist) > $config['max_mods']) {
    modapi_bad('invalid modlist');
}
foreach ($modlist as $mod) {
    if (!is_string($mod) || !preg_match(MODAPI_MOD_PATTERN, $mod)) {
        modapi_bad('invalid modlist entry');
    }
}
$localMods = modapi_int(modapi_field($in, 'LocalMods', false) ?? 0, 0, $config['max_mods']);
if ($localMods === false) {
    modapi_bad('invalid local mods');
}

$modsIn = modapi_field($in, 'Mods', false) ?? [];
if (!is_array($modsIn) || count($modsIn) > $config['max_mods']) {
    modapi_bad('invalid mods');
}
$mods = [];
foreach ($modsIn as $mod) {
    if (!($mod instanceof stdClass)) {
        modapi_bad('invalid mod');
    }
    $modId = modapi_field($mod, 'Id');
    $title = modapi_text(modapi_field($mod, 'Title', false) ?? '', 128);
    $updated = modapi_int(modapi_field($mod, 'TimeUpdated', false) ?? 0, 0, PHP_INT_MAX);
    $needs = modapi_field($mod, 'NeedsUpdate', false) ?? false;
    // The workshop picture: only kept from Steam's image servers, anything else is dropped without failing the push.
    $preview = modapi_field($mod, 'Preview', false) ?? '';
    if (!is_string($modId) || !preg_match(MODAPI_MOD_PATTERN, $modId) || $title === false || $updated === false || !is_bool($needs)
        || !is_string($preview) || strlen($preview) > 512) {
        modapi_bad('invalid mod');
    }
    $mods[] = ['Id' => $modId, 'Title' => $title, 'TimeUpdated' => $updated, 'NeedsUpdate' => $needs, 'Preview' => modapi_preview($preview)];
}

$statusIn = modapi_field($in, 'Status');
if (!($statusIn instanceof stdClass)) {
    modapi_bad('invalid status');
}
$state = modapi_field($statusIn, 'State');
$pending = modapi_field($statusIn, 'Pending', false) ?? 'None';
if (!in_array($state, MODAPI_STATES, true)) {
    modapi_bad('invalid state');
}
if (!in_array($pending, MODAPI_PENDING, true)) {
    modapi_bad('invalid pending');
}
$players = modapi_int(modapi_field($statusIn, 'Players', false) ?? 0, 0, 10000);
$maxPlayers = modapi_int(modapi_field($statusIn, 'MaxPlayers', false) ?? 0, 0, 10000);
if ($players === false || $maxPlayers === false) {
    modapi_bad('invalid players');
}
$times = [];
foreach (['StartedUtc', 'PendingAtUtc', 'PausedUntilUtc'] as $timeName) {
    $times[$timeName] = modapi_utc(modapi_field($statusIn, $timeName, false));
    if ($times[$timeName] === false) {
        modapi_bad('invalid ' . $timeName);
    }
}
$countdown = modapi_field($statusIn, 'Countdown', false) ?? false;
if (!is_bool($countdown)) {
    modapi_bad('invalid countdown');
}
$sent = modapi_utc(modapi_field($in, 'SentUtc', false));
if ($sent === false) {
    modapi_bad('invalid SentUtc');
}

$status = [
    'State' => $state,
    'Players' => $players,
    'MaxPlayers' => $maxPlayers,
    'StartedUtc' => $times['StartedUtc'],
    'Pending' => $pending,
    'PendingAtUtc' => $times['PendingAtUtc'],
    'PausedUntilUtc' => $times['PausedUntilUtc'],
    'Countdown' => $countdown,
];
$modlist = array_values($modlist);

$written = modapi_update($config, $server, function ($old) use ($server, $name, $ip, $port, $password, $modlist, $localMods, $mods, $status, $sent) {
    $now = modapi_now();
    $changed = $now;
    if (is_array($old) && isset($old['Modlist']) && $old['Modlist'] === $modlist && isset($old['ModlistChangedUtc'])) {
        $changed = $old['ModlistChangedUtc'];
    }
    return [
        'Server' => $server,
        'Name' => $name,
        'Connection' => ['IpAddress' => $ip, 'Port' => $port, 'Password' => $password],
        'Modlist' => $modlist,
        'LocalMods' => $localMods,
        'Mods' => $mods,
        'Status' => $status,
        'SentUtc' => $sent,
        'UpdatedUtc' => $now,
        'UpdatedUnix' => time(),
        'ModlistChangedUtc' => $changed,
    ];
});
if (!$written) {
    modapi_fail(500, 'storage');
}
modapi_send(200, ['ok' => true]);
