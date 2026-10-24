<?php
// Generates crates/rustphp-project/data/php_ini_directives.json: every ini
// directive the local PHP knows (core and loaded extensions) with its
// built-in default, changeability and extension, plus the documentation
// comment above it in php.ini-development (PHP License 3.01).
//
// Run through scripts/gen-php-ini-directives.sh, which starts PHP without a
// php.ini (`-n`, so defaults are the built-in ones) and loads every shared
// extension.
//
// Usage: php -n [-d extension=…] gen-php-ini-directives.php <php.ini-development> <out.json>

[$self, $template, $out] = $argv + [null, null, null];
if (!$template || !$out) {
    fwrite(STDERR, "usage: gen-php-ini-directives.php <php.ini-development> <out.json>\n");
    exit(2);
}

// Documentation blocks: the comment lines directly above `name =` / `;name =`.
$docs = [];
$urls = [];
$block = [];
foreach (file($template, FILE_IGNORE_NEW_LINES) as $line) {
    if (preg_match('/^;?\s*([A-Za-z_][A-Za-z0-9_.\-]*)\s*=/', $line, $m) && !str_starts_with(trim($line), '; ')) {
        $name = $m[1];
        $text = [];
        foreach ($block as $c) {
            if (preg_match('~^https?://~', $c)) {
                $urls[$name] ??= $c;
            } elseif (!preg_match('/^(Default|Development|Production) Value:/', $c)) {
                $text[] = $c;
            }
        }
        $doc = trim(implode("\n", $text));
        if ($doc !== '' && !isset($docs[$name])) {
            $docs[$name] = $doc;
        }
        continue;
    }
    $t = trim($line);
    if ($t === '' || $t[0] === '[') {
        $block = [];
    } elseif ($t[0] === ';') {
        $c = trim(ltrim($t, ';'));
        if ($c === '' || preg_match('/^[;\s]*$/', $c) || str_contains($c, ';;;;')) {
            if ($c === '') { continue; }
            $block = [];
        } else {
            $block[] = $c;
        }
    }
}

$owner = [];
foreach (array_merge(get_loaded_extensions(), get_loaded_extensions(true)) as $ext) {
    $list = @ini_get_all($ext, true);
    if (is_array($list)) {
        foreach (array_keys($list) as $name) {
            $owner[$name] = $ext;
        }
    }
}
// Zend extensions (OPcache) register their directives as Core: use the prefix.
$known = array_map(fn ($e) => strtolower(preg_replace('/^Zend /', '', $e)), array_merge(get_loaded_extensions(), get_loaded_extensions(true)));
$byPrefix = function (string $name) use ($known): string {
    $prefix = strtolower(strstr($name, '.', true) ?: '');
    return in_array($prefix, $known, true) ? $prefix : 'Core';
};
$access = [1 => 'user', 2 => 'perdir', 4 => 'system', 6 => 'perdir', 7 => 'all'];
$result = [];
foreach (ini_get_all(null, true) as $name => $info) {
    $result[] = [
        'name' => $name,
        'default' => (string) $info['global_value'],
        'access' => $access[$info['access']] ?? 'all',
        'extension' => $owner[$name] ?? $byPrefix($name),
        'doc' => $docs[$name] ?? '',
        'url' => $urls[$name] ?? '',
    ];
}
usort($result, fn ($a, $b) => strcmp($a['name'], $b['name']));
$meta = [
    'generated_by' => 'scripts/gen-php-ini-directives.sh',
    'php_version' => PHP_VERSION,
    'documentation' => basename($template) . ' from PHP ' . PHP_VERSION . ' (PHP License 3.01)',
];
file_put_contents($out, json_encode(['meta' => $meta, 'directives' => $result], JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE) . "\n");
fwrite(STDERR, count($result) . " directives\n");
