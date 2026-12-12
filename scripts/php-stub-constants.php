<?php
// Tokenize without parsing: source stubs can use syntax newer than local PHP.
$source = stream_get_contents(STDIN);
$tokens = token_get_all($source);
$scopes = [];
$pending = null;
$namespace = '';
$doc = '';
$out = [];
for ($i = 0, $n = count($tokens); $i < $n; $i++) {
    $token = $tokens[$i];
    if (is_array($token)) {
        [$id, $text] = $token;
        if ($id === T_DOC_COMMENT) { $doc = $text; continue; }
        if ($id === T_NAMESPACE) {
            $namespace = '';
            for ($i++; $i < $n; $i++) {
                $part = $tokens[$i];
                if ($part === ';' || $part === '{') break;
                if (is_array($part) && $part[0] !== T_WHITESPACE) $namespace .= $part[1];
            }
            if (($tokens[$i] ?? null) === '{') $scopes[] = 'namespace';
            $doc = '';
            continue;
        }
        if (in_array($id, [T_CLASS, T_INTERFACE, T_TRAIT, T_ENUM], true)) $pending = 'class';
        if ($id === T_CONST && !in_array('class', $scopes, true)) {
            $declaration = 'const';
            for ($i++; $i < $n; $i++) {
                $part = $tokens[$i];
                $declaration .= is_array($part) ? $part[1] : $part;
                if ($part === ';') break;
            }
            $out[] = ['namespace' => $namespace, 'doc' => $doc, 'declaration' => $declaration];
            $doc = '';
        }
    } elseif ($token === '{') {
        $scopes[] = $pending ?? 'other';
        $pending = null;
    } elseif ($token === '}') {
        if (array_pop($scopes) === 'namespace') $namespace = '';
        $doc = '';
    } elseif ($token === ';') {
        $doc = '';
        $pending = null;
    }
}
echo json_encode($out, JSON_THROW_ON_ERROR);
