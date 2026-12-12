#!/usr/bin/env python3
"""Apply independently sourced historical endpoints to staged runtime declarations."""
import json
from pathlib import Path
import re
import sys

PIN = 'dca8d5565b947270a29f232bc54efd9df3b92b94'


# Functions whose PHP 7.4.33 C body returns false where PHP 8 throws ValueError:
# name -> the evidence in the pinned source.
FALSE_BEFORE_8 = {
    'explode': 'ext/standard/string.c PHP_FUNCTION(explode): "Empty delimiter" warning, RETURN_FALSE',
}


def apply(source, members):
    # Registration macros are direct evidence that an API existed in PHP 7.4.
    functions, classes = set(), set()
    for path in sorted(source.rglob('*')):
        if path.suffix not in ('.c', '.h') or 'tests' in path.parts:
            continue
        text = path.read_text(errors='replace')
        functions.update(re.findall(r'\b(?:PHP|ZEND)_(?:DEP_)?(?:FE|FALIAS|NAMED_FE)\s*\(\s*([A-Za-z_][A-Za-z_0-9]*)', text))
        classes.update(re.findall(r'\bREGISTER_SPL_(?:STD_CLASS|SUB_CLASS|CLASS|INTERFACE)(?:_EX)?\s*\(\s*([A-Za-z_][A-Za-z_0-9]*)', text))
        classes.update(re.findall(r'\bINIT_CLASS_ENTRY(?:_EX)?\s*\([^,]+,\s*"([A-Za-z_][A-Za-z_0-9]*)"', text))
    changed = []
    # Limit correction to the attributes preceding the first top-level declaration.
    # Later Since/Until attributes describe signature variants and must survive.
    first = re.compile(r'^((?:(?:final|abstract|readonly)\s+)*(?:class|interface|trait|enum)|function)\s+([A-Za-z_][A-Za-z_0-9]*)', re.M)
    added_in_8 = {'str_contains', 'str_starts_with', 'str_ends_with', 'fdiv', 'get_debug_type', 'get_resource_id', 'preg_last_error_msg'}
    for name in sorted(members):
        if not name.endswith('.php') or name.startswith('meta/'):
            continue
        text = members[name].decode()
        declaration = first.search(text)
        if not declaration:
            continue
        kind, symbol = declaration.groups()
        prefix = text[:declaration.start()]
        inventory = functions if kind == 'function' else classes
        if symbol in inventory:
            corrected = re.sub(r"^#\[\\Since\('[0-9.]*'\)\]\s*\n", '', prefix, flags=re.M)
            if corrected != prefix:
                text = corrected + text[declaration.start():]
                changed.append(name)
        elif symbol in added_in_8 and '#[\\Since(' not in prefix:
            text = prefix + "#[\\Since('8.0')]\n" + text[declaration.start():]
            changed.append(name)
        if symbol in ('utf8_encode', 'utf8_decode'):
            target, origin = ('UTF-8', 'ISO-8859-1') if symbol == 'utf8_encode' else ('ISO-8859-1', 'UTF-8')
            replacement = f"mb_convert_encoding(%parameter0%, '{target}', '{origin}')"
            annotation = f'#[\\RustPHP\\Stub\\Deprecated(replacement: "{replacement}", since: \'8.2\')]\n' 
            text = re.sub(r'(?m)^function ' + symbol + r'\(', lambda match: annotation + match[0], text)
            changed.append(name)
        if kind == 'function' and symbol in FALSE_BEFORE_8:
            # One PHP 8 declaration becomes a PHP 7 variant that may return
            # false and the unchanged PHP 8 one.
            head, body = text[:declaration.start()], text[declaration.start():]
            signature = re.match(r'[^\n]*\): ([^\n]+)\n', body)
            if signature and 'false' not in signature[1] and '#[\\Until(' not in head:
                legacy = body[:signature.end(1)] + '|false' + body[signature.end(1):]
                text = head + "#[\\Until('8.0')]\n" + legacy + "\n#[\\Since('8.0')]\n" + body
                changed.append(name)
        members[name] = text.encode()
    # PHP 7.4 registers this deprecated function; PHP 8 removes it. Its two
    # string parameters and string/false result come from the actual C body.
    members['Core/historical/create_function.php'] = b'''<?php
/**
 * @deprecated 7.2
 * @removed 8.0
 * @return string|false
 * @see https://www.php.net/manual/en/function.create-function.php
 */
#[\\RustPHP\\Stub\\Deprecated(reason: 'Use an anonymous function instead', since: '7.2')]
#[\\Until('8.0')]
function create_function(string $args, string $code) {}
'''
    members['PHP_HISTORICAL_PROVENANCE.json'] = (json.dumps({
        'source': 'https://github.com/php/php-src', 'commit': PIN, 'tag': 'php-7.4.33',
        'license': 'PHP-3.01', 'generator': 'scripts/php-historical-stubs.py',
        'changes': 'Remove false first-declaration Since attributes for APIs registered in PHP 7.4.33; retain later signature variants. Annotate documented PHP 8 additions and supply create_function tombstone. Add documented utf8_encode/decode deprecation and alternative. Add PHP 7 false-returning signature variants evidenced by the C body.',
        'false_before_8': FALSE_BEFORE_8,
        'changed_files': sorted(set(changed)),
        'php8_additions_source': 'https://www.php.net/manual/en/migration80.new-functions.php',
        'utf8_deprecation_source': 'https://www.php.net/manual/en/function.utf8-encode.php',
        'limitations': 'Historical registration evidence is not a complete PHP 7 signature catalog or introduction-version database.'
    }, sort_keys=True, indent=2) + '\n').encode()
    members['LICENSE-PHP74'] = (source / 'LICENSE').read_bytes()
