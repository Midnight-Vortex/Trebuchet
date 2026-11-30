<?php
// Copy this file to config.php and fill it in. config.php is never committed and never shown by the web server.
return [
    // One key per server: server ID => SHA-256 (hex) of its key. Create both with: php tools/genkey.php <id>
    // Server IDs: a-z, 0-9, _ and -, at most 32 characters. The key itself goes into Trebuchet only.
    'keys' => [
        // 'sul' => '<the SHA-256 line that tools/genkey.php prints>',
    ],
    // Where the last state of each server is stored. Better outside the web root, e.g. '/var/lib/modapi'.
    // The default folder data/ next to this file is protected by data/.htaccess on Apache only.
    'data_dir' => __DIR__ . '/data',
    // After this many seconds without a push the state is shown as "Unknown" (Stale: true). Trebuchet pushes every 60 s.
    'stale_after' => 180,
    // Largest accepted push in bytes.
    'max_body' => 262144,
    // Most mods in a list.
    'max_mods' => 1000,

    // The status page a browser gets at index.php (launchers still get JSON at the same address).
    // Language of the page: 'de' or 'en'.
    'language' => 'de',
    // Time zone of the times on the page.
    'timezone' => 'Europe/Berlin',
    // Heading of the page; empty: the server name Trebuchet sends.
    'page_title' => '',
    // Optional picture above the heading: a path on this host ('/assets/logo-banner.webp') or an https address.
    'logo_url' => '',
    // Optional stylesheet, e.g. the one of your site that brings the fonts Cinzel and EB Garamond (path or https).
    'extra_css' => '',
    // Show the address (IP:port) of the server on the page. The JSON always has it.
    'show_address' => true,
];
