<?php
// Golden-test oracle: parses PHP files with nikic/php-parser (newest
// supported PHP version) and writes one JSON line per file with a normalized
// AST: {"path", "ok", "ast"} where every node is [type, ...children] and
// leaves are strings/numbers/null. Attributes (positions, comments) are
// dropped; see `php_golden.rs` for the Rust side of the normalization.
//
// Usage: php nikic_dump.php <autoload.php> <file-list> <out.jsonl>

[$_, $autoload, $list, $out] = $argv;
require $autoload;

use PhpParser\Node;
use PhpParser\ParserFactory;

$parser = (new ParserFactory())->createForNewestSupportedVersion();

function norm($v) {
    if ($v instanceof Node) {
        $type = $v->getType();
        if ($type === 'Stmt_Nop') {
            return null;
        }
        $node = [$type];
        foreach ($v->getSubNodeNames() as $name) {
            $node[] = norm($v->$name);
        }
        return $node;
    }
    if (is_array($v)) {
        $out = [];
        foreach ($v as $item) {
            $n = norm($item);
            if ($n !== null || !($item instanceof Node)) {
                $out[] = $n;
            }
        }
        return ['[]', ...$out];
    }
    if (is_float($v)) {
        // Finite floats stay JSON numbers (shortest round-trip form).
        return is_finite($v) ? $v : ['float', is_nan($v) ? 'NAN' : ($v > 0 ? 'INF' : '-INF')];
    }
    if (is_string($v)) {
        // JSON needs UTF-8: escape other bytes.
        return mb_check_encoding($v, 'UTF-8') ? $v : 'b64:' . base64_encode($v);
    }
    return $v;
}

$fh = fopen($out, 'w');
foreach (file($list, FILE_IGNORE_NEW_LINES | FILE_SKIP_EMPTY_LINES) as $path) {
    $code = file_get_contents($path);
    try {
        $ast = $parser->parse($code);
        $line = ['path' => $path, 'ok' => true, 'ast' => norm($ast)];
    } catch (\Throwable $e) {
        $line = ['path' => $path, 'ok' => false, 'error' => $e->getMessage()];
    }
    ini_set('serialize_precision', '-1');
    fwrite($fh, json_encode($line, JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_PRESERVE_ZERO_FRACTION) . "\n");
}
fclose($fh);
