<?php
// Creates a random key for a server and the line for config.php. Command line only:
//   php tools/genkey.php <server-id>
// The key goes into Trebuchet (Settings, Mod API); only its SHA-256 goes into config.php.
if (PHP_SAPI !== 'cli') {
    http_response_code(404);
    exit;
}
$id = isset($argv[1]) ? $argv[1] : 'default';
if (!preg_match('/^[a-z0-9_-]{1,32}$/', $id)) {
    fwrite(STDERR, "Server ID: a-z, 0-9, _ and -, at most 32 characters.\n");
    exit(1);
}
$key = rtrim(strtr(base64_encode(random_bytes(32)), '+/', '-_'), '=');
$hash = hash('sha256', $key);
echo "Key for Trebuchet (keep it secret, it is shown only now):\n  " . $key . "\n\n";
echo "Line for 'keys' in config.php:\n  '" . $id . "' => '" . $hash . "',\n";
