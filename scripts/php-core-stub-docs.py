#!/usr/bin/env python3
"""Apply independently authored RustPHP generic contracts to staged core stubs.

Usage: php-core-stub-docs.py OUTPUT_STAGE
Only PHPDoc and RustPHP purity metadata changes. The upstream declarations and notices remain intact.
Templates express PHP's offset/iteration/send/return relationships, based on the
runtime contracts documented at https://www.php.net/manual/en/class.arrayaccess.php
and https://www.php.net/manual/en/class.generator.php; no upstream IDE annotations
are used as input. This authored overlay is covered by RustPHP's project license.
"""
import argparse
import json
from pathlib import Path
import re

CONTRACTS = {
    'Traversable': {
        'templates': ['@template-covariant TKey = mixed', '@template-covariant TValue = mixed'],
        'methods': {},
    },
    'Iterator': {
        'templates': ['@template-covariant TKey = mixed', '@template-covariant TValue = mixed',
                      '@extends \\Traversable<TKey, TValue>'],
        'methods': {'current': ['@return TValue'], 'key': ['@return TKey']},
    },
    'IteratorAggregate': {
        'templates': ['@template-covariant TKey = mixed', '@template-covariant TValue = mixed',
                      '@extends \\Traversable<TKey, TValue>'],
        'methods': {'getIterator': ['@return \\Traversable<TKey, TValue>']},
    },
    'ArrayAccess': {
        'templates': ['@template TKey = mixed', '@template TValue = mixed'],
        'methods': {
            'offsetExists': ['@param TKey $offset'],
            'offsetGet': ['@param TKey $offset', '@return TValue'],
            'offsetSet': ['@param TKey|null $offset', '@param TValue $value'],
            'offsetUnset': ['@param TKey $offset'],
        },
    },
    'Generator': {
        'templates': ['@template-covariant TKey = mixed',
                      '@template-covariant TValue = mixed',
                      '@template-contravariant TSend = mixed',
                      '@template-covariant TReturn = mixed',
                      '@implements \\Iterator<TKey, TValue>'],
        'methods': {
            'current': ['@return TValue|null'],
            'key': ['@return TKey|null'],
            'send': ['@param TSend $value', '@return TValue|null'],
            'throw': ['@return TValue|null'],
            'getReturn': ['@return TReturn'],
        },
    },
}


def annotate(source, declaration, tags):
    """Extend the immediately attached PHPDoc, preserving unrelated metadata."""
    match = re.search(r'(?P<indent>^[ \t]*)(?P<decl>' + declaration + ')', source, re.M)
    if match is None:
        raise ValueError('Required core declaration not found: ' + declaration)
    start = match.start()
    prefix = source[:start]
    attached = re.search(r'/\*\*(?:(?!/\*\*).)*?\*/\s*$', prefix, re.S)
    indent = match['indent']
    if attached:
        old = attached.group().strip()
        body = old[3:-2].strip()
        lines = [re.sub(r'^\s*\* ?', '', line).strip() for line in body.splitlines()]
        # Replace only matching tags; native return metadata remains untouched.
        for tag in tags:
            if tag.startswith('@return '):
                lines = [line for line in lines if not line.startswith('@return ')]
            if tag not in lines:
                lines.append(tag)
        start = attached.start()
        line_start = source.rfind("\n", 0, start) + 1
        if not source[line_start:start].strip():
            start = line_start
    else:
        lines = tags
    doc = indent + '/**\n' + ''.join(indent + ' * ' + line + '\n' for line in lines if line) + indent + ' */\n'
    return source[:start] + doc + source[match.start():]


def apply(stage):
    members = []
    for name, contract in CONTRACTS.items():
        path = stage / 'Core' / 'Zend' / (name + '.php')
        source = path.read_text(encoding='utf-8')
        original = source
        source = annotate(source, r'(?:final\s+)?(?:class|interface)\s+' + name + r'\b', contract['templates'])
        for method, tags in contract['methods'].items():
            source = annotate(source, r'public\s+function\s+' + method + r'\s*\(', tags)
        # Guard the central promise: no executable declaration tokens change.
        strip_docs = lambda value: re.sub(r'\s+', '', re.sub(r'/\*\*.*?\*/', '', value, flags=re.S))
        if strip_docs(original) != strip_docs(source):
            raise ValueError('Overlay unexpectedly changed PHP declarations: ' + name)
        path.write_text(source, encoding='utf-8')
        members.append(path.relative_to(stage).as_posix())
    # strlen only observes its string argument; mark discarded calls using the
    # same RustPHP-owned metadata attribute consumed by inspections.
    path = stage / 'Core' / 'Zend' / 'strlen.php'
    source = path.read_text(encoding='utf-8')
    if '#[\\RustPHP\\Stub\\Pure]' not in source:
        source, count = re.subn(r'(?m)^function strlen\b',
            lambda match: '#[\\RustPHP\\Stub\\Pure]\n' + match[0], source)
        if count != 1:
            raise ValueError('Expected exactly one strlen declaration')
        path.write_text(source, encoding='utf-8')
    members.append(path.relative_to(stage).as_posix())
    (stage / 'RUSTPHP_CORE_DOCS_PROVENANCE.json').write_text(json.dumps({
        'author': 'RustPHP contributors', 'generator': 'scripts/php-core-stub-docs.py',
        'license': 'RustPHP project license', 'members': members,
        'changes': 'Independently authored PHPDoc generic traversal, offset and generator contracts, plus strlen purity metadata; upstream declarations retained.',
        'references': ['https://www.php.net/manual/en/class.arrayaccess.php',
                       'https://www.php.net/manual/en/class.generator.php'],
    }, indent=2, sort_keys=True) + '\n', encoding='utf-8')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stage', type=Path)
    apply(parser.parse_args().stage)
