<?php
// Shared code of the Mod API. Not reachable on its own: every entry point defines MODAPI first.
// Runs on PHP 7.4 and newer.
if (!defined('MODAPI')) {
    http_response_code(404);
    exit;
}

// Never show PHP errors or stack traces to a client; they go to the server's error log.
ini_set('display_errors', '0');
ini_set('log_errors', '1');
error_reporting(E_ALL);

const MODAPI_ID_PATTERN = '/^[a-z0-9_-]{1,32}$/';
const MODAPI_MOD_PATTERN = '/^[0-9]{1,20}$/';
const MODAPI_STATES = ['Stopped', 'Starting', 'Online', 'Stopping', 'Crashed'];
const MODAPI_PENDING = ['None', 'Restart', 'Stop', 'Update'];
const MODAPI_MIN_KEY = 32;
const MODAPI_JSON = JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE;

/** Sends a JSON answer and ends the request. */
function modapi_send($code, $data, $extraHeaders = [])
{
    $body = json_encode($data, MODAPI_JSON);
    if ($body === false) {
        $code = 500;
        $body = '{"error":"internal"}';
    }
    http_response_code($code);
    header('Content-Type: application/json; charset=utf-8');
    header('Cache-Control: no-cache');
    header('X-Content-Type-Options: nosniff');
    foreach ($extraHeaders as $line) {
        header($line);
    }
    echo $body;
    exit;
}

function modapi_fail($code, $reason)
{
    modapi_send($code, ['error' => $reason]);
}

/** The settings of config.php with their defaults. Ends the request with 500 when they are missing or broken. */
function modapi_config()
{
    static $config = null;
    if ($config !== null) {
        return $config;
    }
    $file = dirname(__DIR__) . '/config.php';
    if (is_file($file) && function_exists('opcache_invalidate')) {
        // OPcache may keep the compiled config.php for a while (or until PHP restarts, without timestamp checks): an edited
        // config.php has to count at once. Invalidates only when the file changed (always without timestamp checks).
        @opcache_invalidate($file, false);
    }
    $loaded = is_file($file) ? require $file : null;
    if (!is_array($loaded)) {
        error_log('ModAPI: config.php is missing or does not return an array');
        modapi_fail(500, 'not configured');
    }
    $config = array_merge([
        'keys' => [],
        'data_dir' => dirname(__DIR__) . '/data',
        'stale_after' => 180,
        'max_body' => 262144,
        'max_mods' => 1000,
        'language' => 'de',
        'timezone' => 'Europe/Berlin',
        'page_title' => '',
        'logo_url' => '',
        'extra_css' => '',
        'show_address' => true,
        'show_thumbnails' => true,
    ], $loaded);
    // Valid entries go to keys; what is wrong is kept as a short code for the setup page (never a value of config.php).
    $keys = [];
    $problems = [];
    if (is_array($config['keys'])) {
        foreach ($config['keys'] as $id => $value) {
            $hash = is_string($value) ? strtolower(trim($value)) : null;
            if (!is_string($id) || !preg_match(MODAPI_ID_PATTERN, $id)) {
                $problems[] = 'id';
            } elseif ($hash === null || !preg_match('/^[0-9a-f]{64}$/', $hash)) {
                // The key itself (43 characters of A-Z, a-z, 0-9, - and _) instead of its hash is the usual mistake.
                $problems[] = $hash !== null && !preg_match('/^[0-9a-f]*$/', $hash) && preg_match('/^[A-Za-z0-9_-]{32,512}$/', trim($value)) ? 'key' : 'hash';
            } else {
                $keys[$id] = $hash;
                continue;
            }
            error_log('ModAPI: an entry of keys in config.php is not valid and is ignored');
        }
    } else {
        $problems[] = 'not_array';
        error_log('ModAPI: keys in config.php is not a list');
    }
    $known = ['keys', 'data_dir', 'stale_after', 'max_body', 'max_mods', 'language', 'timezone', 'page_title', 'logo_url', 'extra_css', 'show_address', 'show_thumbnails'];
    foreach (array_keys($loaded) as $name) {
        if (!in_array($name, $known, true)) {
            // Most likely a server entry written next to keys instead of inside it.
            $problems[] = is_string($name) && preg_match(MODAPI_ID_PATTERN, $name) ? 'outside:' . $name : 'outside';
        }
    }
    $config['keys'] = $keys;
    $config['key_problems'] = array_values(array_unique($problems));
    $config['stale_after'] = max(1, (int)$config['stale_after']);
    $config['max_body'] = max(1024, (int)$config['max_body']);
    $config['max_mods'] = max(1, (int)$config['max_mods']);
    $config['data_dir'] = rtrim((string)$config['data_dir'], '/\\');
    $config['language'] = $config['language'] === 'en' ? 'en' : 'de';
    $config['timezone'] = is_string($config['timezone']) ? $config['timezone'] : 'UTC';
    $config['page_title'] = is_string($config['page_title']) ? $config['page_title'] : '';
    $config['logo_url'] = modapi_link($config['logo_url']);
    $config['extra_css'] = modapi_link($config['extra_css']);
    $config['show_address'] = (bool)$config['show_address'];
    $config['show_thumbnails'] = (bool)$config['show_thumbnails'];
    return $config;
}

/** A link of the settings for the status page: a path on this host (/...) or an https address, otherwise empty. */
function modapi_link($value)
{
    if (!is_string($value) || $value === '' || strlen($value) > 512 || preg_match('/[\s"\'<>\\\\\x00-\x1F\x7F]/', $value)) {
        return '';
    }
    if (preg_match('#^/(?!/)#', $value) || stripos($value, 'https://') === 0) {
        return $value;
    }
    error_log('ModAPI: logo_url and extra_css must be a path on this host or an https address');
    return '';
}

function modapi_data_file($config, $server)
{
    return $config['data_dir'] . '/' . $server . '.json';
}

/** The stored state of a server, null when nothing was pushed yet. */
function modapi_read($config, $server)
{
    $file = modapi_data_file($config, $server);
    if (!is_file($file)) {
        return null;
    }
    $handle = @fopen($file, 'rb');
    if ($handle === false) {
        return null;
    }
    flock($handle, LOCK_SH);
    $text = stream_get_contents($handle);
    flock($handle, LOCK_UN);
    fclose($handle);
    $data = json_decode((string)$text, true);
    return is_array($data) ? $data : null;
}

/**
 * Runs $change (old state or null => new state) under an exclusive lock of the server and writes the result
 * atomically (temporary file, then rename). Returns false when the storage is not usable.
 */
function modapi_update($config, $server, $change)
{
    $dir = $config['data_dir'];
    if (!is_dir($dir) && !@mkdir($dir, 0750, true)) {
        error_log('ModAPI: the data directory can not be created');
        return false;
    }
    $lock = @fopen($dir . '/' . $server . '.lock', 'cb');
    if ($lock === false || !flock($lock, LOCK_EX)) {
        error_log('ModAPI: the data directory is not writable');
        return false;
    }
    try {
        $new = $change(modapi_read($config, $server));
        $temp = $dir . '/' . $server . '.' . bin2hex(random_bytes(6)) . '.tmp';
        $json = json_encode($new, MODAPI_JSON);
        if ($json === false || @file_put_contents($temp, $json, LOCK_EX) === false) {
            @unlink($temp);
            error_log('ModAPI: the state could not be written');
            return false;
        }
        $file = modapi_data_file($config, $server);
        if (!@rename($temp, $file)) {
            // Windows does not replace an existing file with rename on every PHP version.
            @unlink($file);
            if (!@rename($temp, $file)) {
                @unlink($temp);
                error_log('ModAPI: the state could not be replaced');
                return false;
            }
        }
        return true;
    } finally {
        flock($lock, LOCK_UN);
        fclose($lock);
    }
}

function modapi_now()
{
    return gmdate('Y-m-d\TH:i:s\Z');
}

/** A UTC time like 2026-11-30T18:00:00Z (fractions allowed) as the same form without fractions, false when it is none. */
function modapi_utc($value)
{
    if ($value === null) {
        return null;
    }
    if (!is_string($value) || !preg_match('/^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})(\.\d{1,9})?(Z|\+00:00)$/', $value, $m)) {
        return false;
    }
    $time = DateTime::createFromFormat('!Y-m-d\TH:i:s', $m[1], new DateTimeZone('UTC'));
    if ($time === false || $time->format('Y-m-d\TH:i:s') !== $m[1]) {
        return false;
    }
    return $m[1] . 'Z';
}

/** A clean single-line text of at most $max characters, false when it is no such text. */
function modapi_text($value, $max)
{
    if (!is_string($value) || !preg_match('//u', $value)) {
        return false;
    }
    if (preg_match('/[\x00-\x1F\x7F]/', $value)) {
        return false;
    }
    if (preg_match('/^.{0,' . (int)$max . '}$/us', $value) !== 1) {
        return false;
    }
    return $value;
}

function modapi_int($value, $min, $max)
{
    if (is_float($value) && floor($value) === $value) {
        $value = (int)$value;
    }
    return is_int($value) && $value >= $min && $value <= $max ? $value : false;
}

/** An IP address or a host name (at most 253 characters), or empty when the server does not know it. */
function modapi_host($value)
{
    if (!is_string($value) || strlen($value) > 253) {
        return false;
    }
    if ($value === '' || filter_var($value, FILTER_VALIDATE_IP) !== false) {
        return $value;
    }
    $label = '[a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?';
    return preg_match('/^' . $label . '(\.' . $label . ')*$/', $value) ? $value : false;
}

/**
 * The workshop picture of a mod when it is an https address on Steam's image servers (images.steamusercontent.com,
 * steamuserimages-a.akamaihd.net, *.steamstatic.com), otherwise empty: the status page loads only from there.
 */
function modapi_preview($value)
{
    if (!is_string($value) || strlen($value) > 512
        || !preg_match('#^https://([a-z0-9.-]+)/[A-Za-z0-9/._~%+=-]*(\?[A-Za-z0-9._~%+=&-]*)?$#', $value, $m)) {
        return '';
    }
    $host = $m[1];
    $steam = $host === 'steamuserimages-a.akamaihd.net'
        || preg_match('/(^|\.)steamusercontent\.com$/', $host)
        || preg_match('/\.steamstatic\.com$/', $host);
    return $steam ? $value : '';
}

/** The server whose key was sent in X-ModAPI-Key, null when none matches. Every stored hash is compared. */
function modapi_authenticate($config)
{
    $key = isset($_SERVER['HTTP_X_MODAPI_KEY']) ? (string)$_SERVER['HTTP_X_MODAPI_KEY'] : '';
    if (strlen($key) < MODAPI_MIN_KEY || strlen($key) > 512) {
        return null;
    }
    $hash = hash('sha256', $key);
    $found = null;
    foreach ($config['keys'] as $id => $stored) {
        if (hash_equals($stored, $hash)) {
            $found = $id;
        }
    }
    return $found;
}
