<?php
// The status page: what a browser gets at index.php. Players' launchers ask without text/html and get JSON.
// Runs on PHP 7.4 and newer. Everything shown is escaped, the server password is never shown, no script runs.
if (!defined('MODAPI')) {
    http_response_code(404);
    exit;
}

/** The page is wanted with ?format=html, or by a browser (Accept names text/html) unless ?format=json says otherwise. */
function modapi_wants_html()
{
    $format = isset($_GET['format']) && is_string($_GET['format']) ? $_GET['format'] : '';
    if ($format === 'json') {
        return false;
    }
    if ($format === 'html') {
        return true;
    }
    $accept = isset($_SERVER['HTTP_ACCEPT']) ? strtolower((string)$_SERVER['HTTP_ACCEPT']) : '';
    return strpos($accept, 'text/html') !== false;
}

function modapi_h($value)
{
    return htmlspecialchars((string)$value, ENT_QUOTES | ENT_SUBSTITUTE, 'UTF-8');
}

function modapi_texts($config)
{
    if ($config['language'] === 'en') {
        return [
            'eyebrow' => 'Server status & mod list',
            'states' => ['Online' => 'Online', 'Starting' => 'Starting', 'Stopping' => 'Shutting down', 'Stopped' => 'Offline',
                'Crashed' => 'Crashed', 'Unknown' => 'Unknown'],
            'players' => 'Players',
            'uptime' => 'Up for',
            'pending' => ['Restart' => 'Restart planned', 'Stop' => 'Shutdown planned', 'Update' => 'Update restart planned'],
            'countdown' => 'countdown running',
            'paused' => 'Restarts paused until',
            'address' => 'Address',
            'mods' => 'Mod list',
            'mods_sub' => '%d mods in the load order of the server',
            'col_mod' => 'Mod',
            'col_updated' => 'Workshop version',
            'badge' => 'Server updates',
            'needs_update' => '%d mods have an update the server has not installed yet. It restarts for it soon; until then joining may fail with a mod mismatch.',
            'needs_update_one' => 'One mod has an update the server has not installed yet. It restarts for it soon; until then joining may fail with a mod mismatch.',
            'local_mods' => 'The server also runs %d local mods (not in the workshop, not listed here).',
            'local_mods_one' => 'The server also runs one local mod (not in the workshop, not listed here).',
            'no_mods' => 'The server runs without workshop mods.',
            'no_title' => 'Workshop mod %s',
            'stale' => 'Trebuchet has not reported since %s. The state is unknown; the mod list is the last one known.',
            'updated' => 'Updated',
            'modlist_changed' => 'mod list changed',
            'launcher_url' => 'Address for launchers',
            'all_servers' => 'All servers',
            'refresh' => 'Times in %s, the page refreshes every minute.',
            'choose' => 'Choose a server',
            'no_data_title' => 'No data yet',
            'no_data' => 'Trebuchet has not sent anything for this server yet.',
            'bad_server_title' => 'Unknown server',
            'bad_server' => 'There is no server with this name.',
            'setup_title' => 'No server set up yet',
            'setup_none' => 'config.php has no entry under keys yet. If the line is still commented out, remove the // at its start.',
            'setup_invalid' => 'config.php has entries that are ignored:',
            'setup_id' => 'A server ID is not valid: only a-z, 0-9, _ and -, at most 32 characters.',
            'setup_key' => 'An entry seems to hold the key itself. config.php takes only the hash from the line tools/genkey.php prints for config.php; the key belongs into Trebuchet only.',
            'setup_hash' => 'A value is no SHA-256 hash: it has to be exactly 64 characters, only 0-9 and a-f.',
            'setup_not_array' => 'keys is no list: it has to read \'keys\' => [ ... ].',
            'setup_outside' => 'An entry%s is outside of \'keys\' => [ ... ] and is not read.',
            'setup_example' => 'An entry looks like this (made with php tools/genkey.php sul):',
            'setup_log' => 'Ignored entries are also named in the PHP error log of the web server.',
            'setup_placeholder' => '64 characters of 0-9 and a-f',
            'id_quote' => ' ("%s")',
            'in' => 'in %s',
            'less_minute' => '< 1 min',
            'days' => '%d d',
            'hours' => '%d h',
            'minutes' => '%d min',
            'time_format' => 'Y-m-d H:i',
        ];
    }
    return [
        'eyebrow' => 'Serverstatus & Modliste',
        'states' => ['Online' => 'Online', 'Starting' => 'Startet', 'Stopping' => 'Fährt herunter', 'Stopped' => 'Offline',
            'Crashed' => 'Abgestürzt', 'Unknown' => 'Unbekannt'],
        'players' => 'Spieler',
        'uptime' => 'Läuft seit',
        'pending' => ['Restart' => 'Neustart geplant', 'Stop' => 'Abschaltung geplant', 'Update' => 'Update-Neustart geplant'],
        'countdown' => 'Countdown läuft',
        'paused' => 'Neustarts pausiert bis',
        'address' => 'Adresse',
        'mods' => 'Modliste',
        'mods_sub' => '%d Mods in der Ladereihenfolge des Servers',
        'col_mod' => 'Mod',
        'col_updated' => 'Workshop-Stand',
        'badge' => 'Server aktualisiert',
        'needs_update' => '%d Mods haben ein Update, das der Server noch nicht installiert hat. Er startet dafür bald neu; bis dahin kann der Beitritt mit „Mod mismatch“ scheitern.',
        'needs_update_one' => 'Ein Mod hat ein Update, das der Server noch nicht installiert hat. Er startet dafür bald neu; bis dahin kann der Beitritt mit „Mod mismatch“ scheitern.',
        'local_mods' => 'Dazu laufen %d lokale Mods des Servers (nicht im Workshop, hier nicht aufgeführt).',
        'local_mods_one' => 'Dazu läuft ein lokaler Mod des Servers (nicht im Workshop, hier nicht aufgeführt).',
        'no_mods' => 'Der Server läuft ohne Workshop-Mods.',
        'no_title' => 'Workshop-Mod %s',
        'stale' => 'Trebuchet hat sich seit %s nicht mehr gemeldet. Der Status ist unbekannt; die Modliste ist der letzte bekannte Stand.',
        'updated' => 'Stand',
        'modlist_changed' => 'Modliste geändert',
        'launcher_url' => 'Adresse für Launcher',
        'all_servers' => 'Alle Server',
        'refresh' => 'Zeiten in %s, die Seite aktualisiert sich jede Minute.',
        'choose' => 'Server wählen',
        'no_data_title' => 'Noch keine Daten',
        'no_data' => 'Für diesen Server hat Trebuchet noch nichts gesendet.',
        'bad_server_title' => 'Unbekannter Server',
        'bad_server' => 'Einen Server mit diesem Namen gibt es nicht.',
        'setup_title' => 'Noch kein Server eingerichtet',
        'setup_none' => 'In config.php steht unter keys noch kein Eintrag. Ist die Zeile noch auskommentiert? Dann das // am Anfang entfernen.',
        'setup_invalid' => 'In config.php werden Einträge übergangen:',
        'setup_id' => 'Eine Server-ID ist ungültig: erlaubt sind nur a–z, 0–9, _ und -, höchstens 32 Zeichen.',
        'setup_key' => 'Ein Eintrag enthält offenbar den Schlüssel selbst. In config.php gehört nur der Hash aus der Zeile, die tools/genkey.php für config.php ausgibt; der Schlüssel gehört nur in Trebuchet.',
        'setup_hash' => 'Ein Wert ist kein SHA-256-Hash: Er muss genau 64 Zeichen lang sein, nur 0–9 und a–f.',
        'setup_not_array' => 'keys ist keine Liste: Es muss \'keys\' => [ ... ] heißen.',
        'setup_outside' => 'Ein Eintrag%s steht außerhalb von \'keys\' => [ ... ] und wird nicht gelesen.',
        'setup_example' => 'So sieht ein Eintrag aus (erzeugt mit php tools/genkey.php sul):',
        'setup_log' => 'Übergangene Einträge stehen auch im PHP-Fehlerlog des Webservers.',
        'setup_placeholder' => '64 Zeichen aus 0-9 und a-f',
        'id_quote' => ' („%s“)',
        'in' => 'in %s',
        'less_minute' => '< 1 Min.',
        'days' => '%d Tg.',
        'hours' => '%d Std.',
        'minutes' => '%d Min.',
        'time_format' => 'd.m.Y, H:i \U\h\r',
    ];
}

function modapi_zone($config)
{
    static $zone = null;
    if ($zone === null) {
        try {
            $zone = new DateTimeZone((string)$config['timezone']);
        } catch (Exception $e) {
            $zone = new DateTimeZone('UTC');
        }
    }
    return $zone;
}

/** A stored UTC time (2026-11-30T18:00:00Z) as unix seconds, null when there is none. */
function modapi_unix($utc)
{
    if (!is_string($utc)) {
        return null;
    }
    $time = DateTime::createFromFormat('!Y-m-d\TH:i:s\Z', $utc, new DateTimeZone('UTC'));
    return $time === false ? null : $time->getTimestamp();
}

function modapi_when($config, $t, $unix)
{
    $time = new DateTime('@' . (int)$unix);
    $time->setTimezone(modapi_zone($config));
    return $time->format($t['time_format']);
}

function modapi_duration($t, $seconds)
{
    $seconds = max(0, (int)$seconds);
    if ($seconds < 60) {
        return $t['less_minute'];
    }
    $days = intdiv($seconds, 86400);
    $hours = intdiv($seconds % 86400, 3600);
    $minutes = intdiv($seconds % 3600, 60);
    $parts = [];
    if ($days > 0) {
        $parts[] = sprintf($t['days'], $days);
    }
    if ($hours > 0) {
        $parts[] = sprintf($t['hours'], $hours);
    }
    if ($days === 0 && $minutes > 0) {
        $parts[] = sprintf($t['minutes'], $minutes);
    }
    return implode(' ', $parts);
}

/** The address of this page for a launcher (absolute when the request names a plain host and path). */
function modapi_launcher_url($server)
{
    $query = '?server=' . rawurlencode($server);
    $host = isset($_SERVER['HTTP_HOST']) ? (string)$_SERVER['HTTP_HOST'] : '';
    $path = isset($_SERVER['REQUEST_URI']) ? (string)$_SERVER['REQUEST_URI'] : '';
    $cut = strpos($path, '?');
    if ($cut !== false) {
        $path = substr($path, 0, $cut);
    }
    if (!preg_match('/^[A-Za-z0-9.-]+(:[0-9]{1,5})?$/', $host) || !preg_match('#^/[A-Za-z0-9._~/-]*$#', $path)) {
        return $query;
    }
    $https = (!empty($_SERVER['HTTPS']) && $_SERVER['HTTPS'] !== 'off')
        || (isset($_SERVER['HTTP_X_FORWARDED_PROTO']) && $_SERVER['HTTP_X_FORWARDED_PROTO'] === 'https');
    $path = preg_replace('#/index\.php$#', '/', $path);
    return ($https ? 'https' : 'http') . '://' . $host . $path . $query;
}

function modapi_state_html($t, $state)
{
    $class = isset($t['states'][$state]) ? strtolower($state) : 'unknown';
    $text = isset($t['states'][$state]) ? $t['states'][$state] : $t['states']['Unknown'];
    return '<div class="state state-' . $class . '"><span class="dot" aria-hidden="true"></span><span>' . modapi_h($text) . '</span></div>';
}

function modapi_page_header($config, $t, $name)
{
    $logo = $config['logo_url'] !== '' ? '<img class="logo" src="' . modapi_h($config['logo_url']) . '" alt="">' : '';
    return '<header>' . $logo . '<p class="eyebrow">' . modapi_h($t['eyebrow']) . '</p><h1>' . modapi_h($name) . '</h1></header>';
}

/** Sends a whole page and ends the request. */
function modapi_page_send($config, $code, $title, $body, $method)
{
    $extra = $config['extra_css'] !== '' ? '<link rel="stylesheet" href="' . modapi_h($config['extra_css']) . '">' : '';
    $html = '<!DOCTYPE html><html lang="' . modapi_h($config['language']) . '"><head><meta charset="utf-8">'
        . '<meta name="viewport" content="width=device-width, initial-scale=1"><meta http-equiv="refresh" content="60">'
        . '<title>' . modapi_h($title) . '</title>' . $extra . '<style>' . modapi_page_css() . '</style></head>'
        . '<body><main>' . $body . '</main></body></html>';
    http_response_code($code);
    header('Content-Type: text/html; charset=utf-8');
    header('Cache-Control: no-cache');
    header('X-Content-Type-Options: nosniff');
    header('Vary: Accept');
    header("Content-Security-Policy: default-src 'none'; style-src 'self' https: 'unsafe-inline'; img-src 'self' https: data:; font-src 'self' https: data:; base-uri 'none'; form-action 'none'; frame-ancestors 'self'");
    header('Referrer-Policy: strict-origin-when-cross-origin');
    if ($method !== 'HEAD') {
        echo $html;
    }
    exit;
}

/** A page with one short message (400, 404). */
function modapi_page_message($config, $code, $headline, $text, $method)
{
    $t = modapi_texts($config);
    $name = $config['page_title'] !== '' ? $config['page_title'] : $headline;
    $body = modapi_page_header($config, $t, $name)
        . '<section class="panel"><h2>' . modapi_h($headline) . '</h2><p>' . modapi_h($text) . '</p></section>';
    modapi_page_send($config, $code, $headline, $body, $method);
}

/** No valid server in config.php: says what is wrong (by kind, never a value of config.php) and how an entry looks. */
function modapi_page_setup($config, $method)
{
    $t = modapi_texts($config);
    $items = '';
    foreach ($config['key_problems'] as $problem) {
        if (strpos($problem, 'outside') === 0) {
            $id = strlen($problem) > 8 ? substr($problem, 8) : '';
            $text = sprintf($t['setup_outside'], $id === '' ? '' : sprintf($t['id_quote'], $id));
        } elseif (isset($t['setup_' . $problem])) {
            $text = $t['setup_' . $problem];
        } else {
            continue;
        }
        $items .= '<li>' . modapi_h($text) . '</li>';
    }
    $title = $config['page_title'] !== '' ? $config['page_title'] : $t['setup_title'];
    $body = modapi_page_header($config, $t, $title) . '<section class="panel">'
        . ($config['page_title'] !== '' ? '<h2>' . modapi_h($t['setup_title']) . '</h2>' : '')
        . ($items === '' ? '<p>' . modapi_h($t['setup_none']) . '</p>' : '<p>' . modapi_h($t['setup_invalid']) . '</p><ul>' . $items . '</ul>')
        . '<p>' . modapi_h($t['setup_example']) . '</p>'
        . '<pre><code>' . modapi_h("'keys' => [\n    'sul' => '<" . $t['setup_placeholder'] . ">',\n],") . '</code></pre>'
        . '<p class="muted small">' . modapi_h($t['setup_log']) . '</p></section>';
    modapi_page_send($config, 503, $title, $body, $method);
}

/** The servers of the API side by side, when the address names none and there are several. */
function modapi_page_overview($config, $ids, $method)
{
    $t = modapi_texts($config);
    $cards = '';
    foreach ($ids as $id) {
        $data = modapi_read($config, $id);
        $name = is_array($data) && isset($data['Name']) ? (string)$data['Name'] : $id;
        $state = 'Unknown';
        $line = '';
        if (is_array($data) && isset($data['Status']['State'])) {
            $fresh = isset($data['UpdatedUnix']) && time() - (int)$data['UpdatedUnix'] <= $config['stale_after'];
            if ($fresh) {
                $state = (string)$data['Status']['State'];
                if ($state === 'Online') {
                    $line = '<p class="muted">' . modapi_h($t['players'] . ': ' . (int)$data['Status']['Players'] . ' / ' . (int)$data['Status']['MaxPlayers']) . '</p>';
                }
            }
        }
        $cards .= '<a class="card" href="?server=' . modapi_h(rawurlencode($id)) . '"><h2>' . modapi_h($name) . '</h2>'
            . modapi_state_html($t, $state) . $line . '</a>';
    }
    $title = $config['page_title'] !== '' ? $config['page_title'] : $t['choose'];
    $body = modapi_page_header($config, $t, $title) . '<nav class="servers" aria-label="' . modapi_h($t['choose']) . '">' . $cards . '</nav>'
        . '<footer><p>' . modapi_h(sprintf($t['refresh'], modapi_zone($config)->getName())) . '</p></footer>';
    modapi_page_send($config, 200, $title, $body, $method);
}

/** The page of one server: state, address and the mod list in server order. */
function modapi_page_server($config, $server, $data, $stale, $status, $method, $several)
{
    $t = modapi_texts($config);
    $now = time();
    $name = $config['page_title'] !== '' ? $config['page_title'] : (string)$data['Name'];
    $state = isset($status['State']) ? (string)$status['State'] : 'Unknown';
    $body = modapi_page_header($config, $t, $name);

    if ($stale) {
        $since = modapi_unix(isset($data['UpdatedUtc']) ? $data['UpdatedUtc'] : null);
        $body .= '<p class="notice warn" role="status">' . modapi_h(sprintf($t['stale'], $since === null ? '?' : modapi_when($config, $t, $since))) . '</p>';
    }

    // The state and what is planned.
    $facts = [];
    if ($state === 'Online') {
        $facts[] = [$t['players'], (int)$status['Players'] . ' / ' . (int)$status['MaxPlayers'], ''];
    }
    $started = modapi_unix(isset($status['StartedUtc']) ? $status['StartedUtc'] : null);
    if (($state === 'Online' || $state === 'Starting') && $started !== null) {
        $facts[] = [$t['uptime'], modapi_duration($t, $now - $started), ''];
    }
    $pending = isset($status['Pending']) ? (string)$status['Pending'] : 'None';
    if (($state === 'Online' || $state === 'Starting') && isset($t['pending'][$pending])) {
        $at = modapi_unix(isset($status['PendingAtUtc']) ? $status['PendingAtUtc'] : null);
        $value = $at === null ? '–' : modapi_when($config, $t, $at) . ' (' . sprintf($t['in'], modapi_duration($t, $at - $now)) . ')';
        if (!empty($status['Countdown'])) {
            $value .= ' · ' . $t['countdown'];
        }
        $facts[] = [$t['pending'][$pending], $value, ''];
    }
    $paused = modapi_unix(isset($status['PausedUntilUtc']) ? $status['PausedUntilUtc'] : null);
    if ($state !== 'Unknown' && $paused !== null && $paused > $now) {
        $facts[] = [$t['paused'], modapi_when($config, $t, $paused), ''];
    }
    $connection = isset($data['Connection']) && is_array($data['Connection']) ? $data['Connection'] : [];
    if ($config['show_address'] && !empty($connection['IpAddress'])) {
        $facts[] = [$t['address'], $connection['IpAddress'] . ':' . (int)$connection['Port'], 'mono'];
    }
    $list = '';
    foreach ($facts as $fact) {
        $list .= '<div><dt>' . modapi_h($fact[0]) . '</dt><dd' . ($fact[2] !== '' ? ' class="' . $fact[2] . '"' : '') . '>' . modapi_h($fact[1]) . '</dd></div>';
    }
    $body .= '<section class="panel status">' . modapi_state_html($t, $state) . ($list !== '' ? '<dl class="facts">' . $list . '</dl>' : '') . '</section>';

    // The mod list in the order of the server, with what the update check knows of each mod.
    $known = [];
    foreach (isset($data['Mods']) && is_array($data['Mods']) ? $data['Mods'] : [] as $mod) {
        if (is_array($mod) && isset($mod['Id'])) {
            $known[(string)$mod['Id']] = $mod;
        }
    }
    $modlist = isset($data['Modlist']) && is_array($data['Modlist']) ? $data['Modlist'] : [];
    // Workshop pictures straight from Steam: only when switched on and Trebuchet sent at least one (older ones send none).
    $thumbs = false;
    if ($config['show_thumbnails']) {
        foreach ($known as $mod) {
            if (isset($mod['Preview']) && modapi_preview($mod['Preview']) !== '') {
                $thumbs = true;
                break;
            }
        }
    }
    $rows = '';
    $outdated = 0;
    foreach ($modlist as $index => $id) {
        $id = (string)$id;
        $mod = isset($known[$id]) ? $known[$id] : null;
        $title = $mod !== null && isset($mod['Title']) && $mod['Title'] !== '' ? (string)$mod['Title'] : '';
        $needs = $mod !== null && !empty($mod['NeedsUpdate']);
        if ($needs) {
            $outdated++;
        }
        $updated = $mod !== null && !empty($mod['TimeUpdated']) ? modapi_when($config, $t, (int)$mod['TimeUpdated']) : '–';
        $link = '<a href="https://steamcommunity.com/sharedfiles/filedetails/?id=' . modapi_h($id) . '" target="_blank" rel="noopener noreferrer">'
            . modapi_h($title !== '' ? $title : sprintf($t['no_title'], $id)) . '</a>';
        $cell = $link . ($title !== '' ? '<span class="id">' . modapi_h($id) . '</span>' : '');
        if ($thumbs) {
            $preview = $mod !== null && isset($mod['Preview']) ? modapi_preview($mod['Preview']) : '';
            // Steam scales the picture itself (128 px for sharp screens, shown at 64 px), so only a few KB travel.
            $picture = $preview === '' ? '<span class="thumb none" aria-hidden="true"></span>'
                : '<img class="thumb" src="' . modapi_h(strpos($preview, '?') === false ? $preview . '?imw=128&imh=128&ima=fit&impolicy=Letterbox&imcolor=%23000000&letterbox=false' : $preview)
                . '" width="64" height="64" alt="" loading="lazy" decoding="async" referrerpolicy="no-referrer">';
            $cell = '<div class="mod">' . $picture . '<div>' . $cell . '</div></div>';
        }
        $rows .= '<tr' . ($needs ? ' class="needs"' : '') . '><td class="num">' . ($index + 1) . '</td><td>' . $cell
            . '</td><td class="when">' . modapi_h($updated)
            . ($needs ? '<span class="badge">' . modapi_h($t['badge']) . '</span>' : '') . '</td></tr>';
    }
    $mods = '<section class="panel"><div class="panel-head"><h2>' . modapi_h($t['mods']) . '</h2><p>' . modapi_h(sprintf($t['mods_sub'], count($modlist))) . '</p></div>';
    if ($outdated > 0) {
        $mods .= '<p class="notice">' . modapi_h($outdated === 1 ? $t['needs_update_one'] : sprintf($t['needs_update'], $outdated)) . '</p>';
    }
    if ($rows !== '') {
        $mods .= '<div class="table-wrap"><table' . ($thumbs ? ' class="thumbs"' : '') . '><thead><tr><th scope="col">#</th><th scope="col">' . modapi_h($t['col_mod']) . '</th><th scope="col">'
            . modapi_h($t['col_updated']) . '</th></tr></thead><tbody>' . $rows . '</tbody></table></div>';
    } else {
        $mods .= '<p class="muted">' . modapi_h($t['no_mods']) . '</p>';
    }
    $local = isset($data['LocalMods']) ? (int)$data['LocalMods'] : 0;
    if ($local > 0) {
        $mods .= '<p class="muted small">' . modapi_h($local === 1 ? $t['local_mods_one'] : sprintf($t['local_mods'], $local)) . '</p>';
    }
    $body .= $mods . '</section>';

    // Footer: when, and where launchers read the same data.
    $updatedAt = modapi_unix(isset($data['UpdatedUtc']) ? $data['UpdatedUtc'] : null);
    $changedAt = modapi_unix(isset($data['ModlistChangedUtc']) ? $data['ModlistChangedUtc'] : null);
    $when = [];
    if ($updatedAt !== null) {
        $when[] = $t['updated'] . ': ' . modapi_when($config, $t, $updatedAt);
    }
    if ($changedAt !== null) {
        $when[] = $t['modlist_changed'] . ': ' . modapi_when($config, $t, $changedAt);
    }
    $url = modapi_launcher_url($server);
    $body .= '<footer><p>' . modapi_h(implode(' · ', $when)) . '</p>'
        . '<p>' . modapi_h($t['launcher_url']) . ': <a href="' . modapi_h($url . '&format=json') . '"><span class="mono">' . modapi_h($url) . '</span></a>'
        . ($several ? ' · <a href="./">' . modapi_h($t['all_servers']) . '</a>' : '') . '</p>'
        . '<p>' . modapi_h(sprintf($t['refresh'], modapi_zone($config)->getName())) . '</p></footer>';

    modapi_page_send($config, 200, $name, $body, $method);
}

function modapi_page_css()
{
    // Colors and type of the Slingshot launcher. Cinzel and EB Garamond are used when the visitor has them or the
    // stylesheet of extra_css brings them; otherwise Palatino or Georgia.
    $corner = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 28 28' fill='none' stroke='%23d9a43a' stroke-width='1' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='M.5 28V.5H28'/%3E%3Cpath d='M.5 6A5.5 5.5 0 0 0 6 .5M.5 12A11.5 11.5 0 0 0 12 .5'/%3E%3Cpath d='M9.6 9.6 12 12'/%3E%3Cpath d='M15.2 13 13 10.8 10.8 13 13 15.2Z' fill='%23f3d27a' stroke='none'/%3E%3C/svg%3E";
    return ':root{--russ:#080607;--wein:#1a0b0c;--blut:#7a1410;--panel:rgba(14,10,7,.92);--gold:#d9a43a;--gold-hell:#f3d27a;--gold-d:#b8892f;'
        . '--perl:#e9dcb8;--asche:#a69a82;--hair:rgba(217,164,58,.4);--hair-soft:rgba(217,164,58,.16);--ok:#b9d39a;--ember:#f0552f;'
        . '--f-dark:"Cinzel","Trajan Pro","Palatino Linotype",Palatino,Georgia,serif;--f-text:"EB Garamond","Palatino Linotype",Palatino,Georgia,serif;'
        . '--corner:url("' . $corner . '")}'
        . '*{box-sizing:border-box}html{background:var(--russ)}'
        . 'body{margin:0;min-height:100vh;color:var(--perl);font-family:var(--f-text);font-size:17px;line-height:1.5;'
        . 'background:radial-gradient(ellipse 80% 50% at 50% -8%,rgba(122,20,16,.38),transparent 70%),radial-gradient(ellipse 90% 60% at 50% 110%,var(--wein),transparent 70%),var(--russ);background-attachment:fixed}'
        . 'main{max-width:940px;margin:0 auto;padding:52px 20px 40px}'
        . 'header{text-align:center;margin-bottom:30px}'
        . '.logo{display:block;max-width:min(540px,100%);height:auto;margin:0 auto 20px}'
        . '.eyebrow{margin:0 0 8px;font-family:var(--f-dark);font-size:12px;letter-spacing:.3em;text-transform:uppercase;color:var(--gold-d)}'
        . 'h1{margin:0;font-family:var(--f-dark);font-weight:500;font-size:clamp(26px,4.6vw,42px);letter-spacing:.08em;line-height:1.2;color:var(--gold-hell);text-shadow:0 0 28px rgba(217,164,58,.22)}'
        . 'h1::after{content:"";display:block;width:200px;max-width:60%;height:1px;margin:18px auto 0;background:linear-gradient(90deg,transparent,var(--gold),transparent)}'
        . 'h2{margin:0;font-family:var(--f-dark);font-weight:500;font-size:16px;letter-spacing:.14em;text-transform:uppercase;color:var(--gold-hell)}'
        . '.panel{position:relative;margin:0 0 22px;padding:24px 26px;background:var(--panel);border:1px solid var(--hair);box-shadow:0 12px 40px rgba(0,0,0,.5)}'
        . '.panel::before,.panel::after{content:"";position:absolute;width:28px;height:28px;background:var(--corner) no-repeat;pointer-events:none}'
        . '.panel::before{top:-1px;left:-1px}.panel::after{right:-1px;bottom:-1px;transform:rotate(180deg)}'
        . '.panel>p{margin:12px 0 0}.panel>p:first-child{margin-top:0}.panel-head{display:flex;flex-wrap:wrap;align-items:baseline;justify-content:space-between;gap:4px 16px;margin-bottom:14px}'
        . '.panel-head p{margin:0;color:var(--asche);font-size:15px}'
        . '.state{display:flex;align-items:center;gap:12px;font-family:var(--f-dark);font-size:22px;letter-spacing:.12em;text-transform:uppercase}'
        . '.dot{flex:none;width:12px;height:12px;border-radius:50%;background:currentColor;box-shadow:0 0 12px currentColor}'
        . '.state-online{color:var(--ok)}.state-starting,.state-stopping{color:var(--gold)}.state-crashed{color:var(--ember)}.state-stopped,.state-unknown{color:var(--asche)}'
        . '.state-online .dot,.state-starting .dot,.state-stopping .dot{animation:pulse 2.4s ease-in-out infinite}'
        . '@keyframes pulse{50%{opacity:.55;box-shadow:0 0 3px currentColor}}@media (prefers-reduced-motion:reduce){.dot{animation:none!important}}'
        . '.facts{display:grid;grid-template-columns:repeat(auto-fit,minmax(190px,1fr));gap:16px 28px;margin:20px 0 0;padding:18px 0 0;border-top:1px solid var(--hair-soft)}'
        . '.facts div{min-width:0}dt{font-family:var(--f-dark);font-size:11px;letter-spacing:.18em;text-transform:uppercase;color:var(--gold)}'
        . 'dd{margin:3px 0 0;font-size:18px;overflow-wrap:anywhere}'
        . '.mono{font-family:Consolas,"Cascadia Mono","DejaVu Sans Mono",monospace;font-size:.92em;letter-spacing:0}dd.mono{user-select:all}'
        . '.notice{margin:0 0 22px;padding:12px 16px;border:1px solid var(--hair-soft);border-left:3px solid var(--gold);background:rgba(217,164,58,.07)}'
        . '.notice.warn{border-left-color:var(--ember);background:rgba(240,85,47,.09)}.panel .notice{margin:0 0 16px}'
        . '.table-wrap{overflow-x:auto}table{width:100%;border-collapse:collapse}'
        . 'th{text-align:left;font-family:var(--f-dark);font-weight:500;font-size:11px;letter-spacing:.16em;text-transform:uppercase;color:var(--gold);padding:8px 10px;border-bottom:1px solid var(--hair)}'
        . 'td{padding:9px 10px;border-bottom:1px solid var(--hair-soft);vertical-align:top}tbody tr:hover{background:rgba(217,164,58,.05)}'
        . 'td.num{width:3em;color:var(--asche);font-variant-numeric:tabular-nums}td.when{white-space:nowrap;color:var(--asche);font-variant-numeric:tabular-nums}'
        . 'tr.needs td.when{color:var(--perl)}table.thumbs td{vertical-align:middle}'
        . '.mod{display:flex;align-items:center;gap:14px}.mod>div{min-width:0}'
        . '.thumb{flex:none;display:block;width:64px;height:64px;object-fit:cover;background:#000;border:1px solid var(--hair-soft)}'
        . '.thumb.none{background:rgba(217,164,58,.05)}tr.needs .thumb{border-color:var(--ember)}'
        . 'a{color:var(--gold-hell);text-decoration:none;border-bottom:1px dotted var(--gold-d)}a:hover{color:#fff3c4;border-bottom-color:var(--gold-hell)}'
        . 'a:focus-visible{outline:2px solid var(--gold);outline-offset:3px}'
        . '.id{display:block;font-size:13px;color:var(--asche);font-variant-numeric:tabular-nums}'
        . '.badge{display:inline-block;margin-left:10px;padding:1px 8px;border:1px solid var(--ember);color:var(--ember);font-family:var(--f-dark);font-size:10px;letter-spacing:.14em;text-transform:uppercase;vertical-align:2px}'
        . '.muted{color:var(--asche)}.small{font-size:15px}'
        . '.panel ul{margin:10px 0 0;padding-left:22px}.panel li{margin:6px 0}.panel li::marker{color:var(--gold)}'
        . 'pre{margin:10px 0 0;padding:12px 14px;overflow-x:auto;background:rgba(0,0,0,.45);border:1px solid var(--hair-soft)}'
        . 'code{font-family:Consolas,"Cascadia Mono","DejaVu Sans Mono",monospace;font-size:15px;color:var(--perl)}'
        . '.servers{display:grid;gap:16px;grid-template-columns:repeat(auto-fit,minmax(250px,1fr))}'
        . '.card{position:relative;display:block;padding:20px 22px;background:var(--panel);border:1px solid var(--hair);color:var(--perl)}'
        . '.card:hover{border-color:var(--gold);color:var(--perl)}.card h2{margin-bottom:10px}.card .state{font-size:16px}.card p{margin:8px 0 0}'
        . 'footer{margin-top:30px;text-align:center;color:var(--asche);font-size:14px}footer p{margin:4px 0}footer a{border-bottom:none}'
        . '@media (max-width:560px){main{padding-top:32px}.panel{padding:20px 16px}'
        . 'thead{display:none}tbody tr{display:grid;grid-template-columns:2.2em 1fr;padding:8px 0;border-bottom:1px solid var(--hair-soft)}'
        . 'td{padding:2px 4px;border-bottom:0}td.num{width:auto;grid-row:span 2}td.when{grid-column:2;white-space:normal;font-size:15px}}';
}
