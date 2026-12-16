#!/usr/bin/env python3
"""Generate declaration-only supplemental stubs from official PHP extension docs.

Usage: php-manual-stubs.py DOC_EXTENSIONS_CHECKOUT OUTPUT_DIRECTORY
No network access or third-party Python modules are required. Existing extension
folders are skipped so higher-fidelity runtime stubs take precedence. Documentation
is incomplete: overloads retain one declaration and PHPDoc alternatives; unresolved entities,
non-native types and defaults are deliberately conservative. These are indexer
inputs, not executable implementations or promises of complete extension coverage.
"""
import argparse
import collections
import json
import re
import subprocess
from pathlib import Path
import xml.etree.ElementTree as ET

SOURCE = 'https://github.com/php/doc-extensions'
PIN = 'ee9166267b0e0313b1ccddc97f50065f26f44136'
IDENT = re.compile(r'^[A-Za-z_\x80-\xff][A-Za-z_0-9\x80-\xff]*$')
NAME = re.compile(r'^\\?[A-Za-z_][A-Za-z_0-9]*(?:\\[A-Za-z_][A-Za-z_0-9]*)*$')


def text(node):
    return ''.join(node.itertext()).strip() if node is not None else ''


def xml(path):
    raw = path.read_text(encoding='utf-8')
    # Preserve common inline type names in summaries without resolving external entities.
    raw = re.sub(r'&(array|string|bool|int|float|object|resource|mixed|null|true|false);',
                 lambda m: m[1], raw)
    # Keep predefined/numeric XML entities, remove documentation cross references.
    raw = re.sub(r'&([A-Za-z_][\w.:-]*);', lambda m: m[0] if m[1] in
                 {'amp', 'lt', 'gt', 'apos', 'quot'} else '', raw)
    root = ET.fromstring(raw)
    for node in root.iter():
        node.tag = node.tag.rsplit('}', 1)[-1]
    return root


def typename(node):
    if node is None:
        return ''
    nested = node.findall('type')
    value = '|'.join(typename(n) for n in nested) if nested else text(node)
    value = {'integer': 'int', 'boolean': 'bool', 'double': 'float'}.get(value, value)
    parts = value.split('|')
    if not all(NAME.fullmatch(p) for p in parts) or any(p in
            {'resource', 'number', 'numeric', 'scalar', 'callback'} for p in parts):
        return ''
    if 'mixed' in parts:
        return 'mixed'
    return '|'.join(p if p in {'int', 'float', 'string', 'bool', 'array', 'object',
                   'mixed', 'void', 'never', 'null', 'false', 'true', 'callable',
                   'iterable', 'self', 'static', 'parent'} else '\\' + p.lstrip('\\')
                   for p in parts)


def signature(node):
    if node.find('methodname/replaceable') is not None:
        return None
    name = text(node.find('methodname')).replace('->', '::')
    if (not name or len(name.split('::')) > 2
            or not all(NAME.fullmatch(p) for p in name.split('::'))
            or ('::' in name and not IDENT.fullmatch(name.rsplit('::', 1)[-1]))):
        return None
    params = []
    seen = set()
    for index, param in enumerate(node.findall('methodparam')):
        parameter = param.find('parameter')
        raw = text(parameter).lstrip('$')
        variadic = '...' in raw or (parameter is not None and parameter.get('role') == 'variadic')
        raw = raw.replace('...', '')
        if not IDENT.fullmatch(raw):
            raw = 'arg' + str(index + 1)
        base, suffix = raw, index + 1
        while raw in seen:
            raw = base + str(suffix)
            suffix += 1
        seen.add(raw)
        typ = typename(param.find('type'))
        ref = '&' if parameter is not None and parameter.get('role') == 'reference' else ''
        default = text(param.find('initializer'))
        optional = param.get('choice') == 'opt' or bool(default)
        # A documented optional default may be symbolic or prose. Null is a safe
        # indexing placeholder when no executable default is available.
        if optional and not variadic:
            if typ and typ not in {'mixed', 'null'} and 'null' not in typ.split('|'):
                typ += '|null'
        rendered = (typ + ' ' if typ else '') + ref + ('...' if variadic else '') + '$' + raw
        if optional and not variadic:
            rendered += ' = null'
        params.append(rendered)
    modifiers = [text(n) for n in node.findall('modifier')]
    ret = typename(node.find('type'))
    if name.split('::')[-1].lower() in {'__construct', '__destruct'}:
        ret = ''
    visibility = next((m for m in modifiers if m in ('private', 'protected', 'public')), 'public')
    prefix = (visibility + ' ' + ('static ' if 'static' in modifiers else '')) if '::' in name else ''
    short = name.split('::')[-1].rsplit('\\', 1)[-1]
    return name, prefix + 'function ' + short + '(' + ', '.join(params) + ')' + (': ' + ret if ret else '') + ' {}'


def class_declaration(node):
    """Read only direct DocBook relationships, never nested member synopses."""
    kind = 'interface' if node.get('class') == 'interface' else 'class'
    owners = node.findall('oointerface' if kind == 'interface' else 'ooclass')
    if not owners:
        return None
    name = text(owners[0].find('classname' if kind == 'class' else 'interfacename'))
    if not NAME.fullmatch(name):
        return None
    name = name.lstrip('\\')

    def names(nodes, tag):
        result = []
        for owner in nodes:
            value = text(owner.find(tag))
            if NAME.fullmatch(value):
                value = value.lstrip('\\')
                if value.lower() != name.lower() and value.lower() not in {n.lower() for n in result}:
                    result.append(value)
        return result

    # Some manuals repeat the owner and list its bases in classsynopsisinfo.
    owners.extend(node.findall('classsynopsisinfo/' + ('oointerface' if kind == 'interface' else 'ooclass')))
    parents = names(owners[1:], 'classname' if kind == 'class' else 'interfacename')
    interfaces = names(node.findall('oointerface') + node.findall('classsynopsisinfo/oointerface'), 'interfacename') if kind == 'class' else []
    declaration = kind + ' ' + name.rsplit('\\', 1)[-1]
    if parents:
        declaration += ' extends ' + ', '.join('\\' + p for p in (parents[:1] if kind == 'class' else parents))
    if interfaces:
        declaration += ' implements ' + ', '.join('\\' + i for i in interfaces)
    return name, kind, declaration


def manual_constants(root):
    """Only declaration terms in a constants appendix, never examples or references."""
    for term in root.findall('.//varlistentry/term'):
        for constant in term.findall('constant'):
            name = text(constant).lstrip('\\')
            if all(IDENT.fullmatch(part) for part in name.split('\\')):
                yield name, typename(term.find('type'))


def class_constants(synopsis):
    """Extract constant fields only; properties and prose are not declarations."""
    for field in synopsis.findall('fieldsynopsis'):
        if 'const' not in [text(n) for n in field.findall('modifier')]:
            continue
        name = text(field.find('varname'))
        name = name.rsplit('::', 1)[-1]
        if IDENT.fullmatch(name):
            yield name, typename(field.find('type'))


def class_properties(synopsis):
    for field in synopsis.findall('fieldsynopsis'):
        modifiers = [text(n) for n in field.findall('modifier')]
        visibility = next((m for m in modifiers if m in ('private', 'protected', 'public')), None)
        if 'const' in modifiers or not visibility:
            continue
        name = text(field.find('varname')).rsplit('::', 1)[-1].lstrip('$')
        if not IDENT.fullmatch(name):
            continue
        typ = typename(field.find('type'))
        if set(typ.split('|')) & {'callable', 'void', 'never', 'static'}:
            typ = ''
        parts = [visibility]
        if 'static' in modifiers:
            parts.append('static')
        if typ:
            parts.append(typ)
        yield name, ' '.join([*parts, '$' + name + ';'])


def api_synopses(node):
    # Parameter sections describe callback prototypes which are not global APIs.
    if node.tag == 'chapter':
        # Tutorial chapters contain illustrative prototypes (e.g. ev and event).
        for entry in node.iter('refentry'):
            yield from api_synopses(entry)
        return
    if node.tag in ('methodsynopsis', 'constructorsynopsis', 'destructorsynopsis'):
        yield node
        return
    if node.tag == 'refsect1' and node.get('role') not in (None, 'description'):
        return
    for child in node:
        yield from api_synopses(child)


def remember_signature(items, key, declaration, doc):
    if key not in items:
        items[key] = ([], doc)
    signatures, _ = items[key]
    if declaration not in signatures:
        signatures.append(declaration)


def overload_documentation(doc, signatures):
    if len(signatures) < 2:
        return doc
    alternatives = [' * @overload ' + item.removesuffix(' {}') for item in signatures[1:]]
    if doc.startswith('/**\n'):
        return doc.removesuffix(' */') + '\n'.join(alternatives) + '\n */'
    return '/**\n * ' + doc[4:-3] + '\n' + '\n'.join(alternatives) + '\n */'


def documentation(path, summary):
    link = '@see ' + SOURCE + '/blob/' + PIN + '/' + path
    if not summary:
        return '/** ' + link + ' */'
    return '/**\n * ' + summary.replace('*/', '* /') + '\n * ' + link + '\n */'


def generate(source, output):
    revision = subprocess.check_output(['git', '-C', str(source), 'rev-parse', 'HEAD'], text=True).strip()
    if revision != PIN:
        raise SystemExit(f'Expected php/doc-extensions {PIN}, got {revision}; update the reviewed pin explicitly')
    counts = {}
    errors = []
    for extension in sorted((source / 'reference').iterdir()):
        if not extension.is_dir() or (output / extension.name).exists():
            continue
        functions, classes = {}, collections.defaultdict(dict)
        declarations, constants = {}, {}
        members = collections.defaultdict(dict)
        properties = collections.defaultdict(dict)
        for path in sorted(extension.rglob('*.xml')):
            try:
                root = xml(path)
            except ET.ParseError as exc:
                errors.append({'file': str(path.relative_to(source)), 'error': str(exc)})
                continue
            relative = path.relative_to(source).as_posix()
            if path.name == 'constants.xml':
                for name, typ in manual_constants(root):
                    constants.setdefault(name, (typ, relative))
            purposes = {}
            for entry in root.iter('refnamediv'):
                purpose = ' '.join(text(entry.find('refpurpose')).split())
                for ref in entry.findall('refname'):
                    purposes[text(ref).replace('->', '::').lower()] = purpose
            for synopsis in root.iter('classsynopsis'):
                declaration = class_declaration(synopsis)
                if declaration is not None:
                    cls, kind, header = declaration
                    classes[cls]
                    declarations.setdefault(cls, (kind, header))
                    for constant, typ in class_constants(synopsis):
                        members[cls].setdefault(constant, (typ, relative))
                    if kind == 'class':
                        for prop, declaration in class_properties(synopsis):
                            properties[cls].setdefault(prop, (declaration, relative))
            for synopsis in api_synopses(root):
                result = signature(synopsis)
                if result is None:
                    continue
                name, declaration = result
                doc = documentation(relative, purposes.get(name.lower()))
                if '::' in name:
                    cls, method = name.rsplit('::', 1)
                    cls = cls.lstrip('\\')
                    remember_signature(classes[cls], method.lower(), declaration, doc)
                else:
                    remember_signature(functions, name.lstrip('\\').lower(), declaration, doc)
        if not functions and not classes and not constants:
            continue
        lines = ['<?php', '// Derived from PHP Documentation Group documentation (CC-BY-3.0-or-later).',
                 '// See PHP_MANUAL_PROVENANCE.json and LICENSE-PHP-MANUAL.']
        namespaces = collections.defaultdict(list)
        for name, (typ, path) in sorted(constants.items()):
            namespace, _, short = name.rpartition('\\')
            annotation = '@var ' + typ + ' ' if typ else ''
            namespaces[namespace].extend(['/** ' + annotation + '@see ' + SOURCE + '/blob/' + PIN + '/' + path + ' */',
                                          'const ' + short + ' = null;'])
        for cls, methods in sorted(classes.items()):
            namespace, _, short = cls.lstrip('\\').rpartition('\\')
            kind, header = declarations.get(cls, ('class', 'class ' + short))
            body = [header + ' {']
            for constant, (typ, path) in sorted(members[cls].items()):
                annotation = '@var ' + typ + ' ' if typ else ''
                body.extend(['    /** ' + annotation + '@see ' + SOURCE + '/blob/' + PIN + '/' + path + ' */',
                             '    public const ' + constant + ' = null;'])
            for declaration, path in properties[cls].values():
                body.extend(['    ' + documentation(path, None), '    ' + declaration])
            for signatures, doc in methods.values():
                declaration = signatures[0]
                doc = overload_documentation(doc, signatures)
                if kind == 'interface':
                    declaration = declaration.removesuffix(' {}') + ';'
                body.extend('    ' + line for line in doc.splitlines())
                body.append('    ' + declaration)
            body.append('}')
            namespaces[namespace].extend(body)
        for name, (signatures, doc) in sorted(functions.items()):
            declaration = signatures[0]
            doc = overload_documentation(doc, signatures)
            namespace, _, short = name.lstrip('\\').rpartition('\\')
            namespaces[namespace].extend([doc, declaration])
        for namespace, body in sorted(namespaces.items()):
            lines.extend(['namespace ' + namespace + ' {' if namespace else 'namespace {', *body, '}'])
        target = output / extension.name / (extension.name + '.php')
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text('\n'.join(lines) + '\n', encoding='utf-8')
        counts[extension.name] = {'functions': len(functions), 'classes': len(classes),
                                  'properties': sum(map(len, properties.values())),
                                  'constants': len(constants), 'class_constants': sum(map(len, members.values())), 'methods': sum(map(len, classes.values()))}
    output.mkdir(parents=True, exist_ok=True)
    provenance = {'source': SOURCE, 'commit': revision, 'license': 'CC-BY-3.0-or-later',
                  'attribution': 'PHP Documentation Group', 'generator': 'scripts/php-manual-stubs.py',
                  'changes': 'DocBook API synopses transformed into declaration-only PHP; one declaration retained with alternate overloads in PHPDoc; optional defaults normalized to null; documented class/interface inheritance retained; refpurpose summaries and documented class constants, properties, constructors and destructors retained, constant values normalized to null, unresolved entities omitted.',
                  'limitations': 'Documented APIs only; aliases without synopses, relationships expressed only through unresolved entities, and undocumented APIs are not reconstructed.',
                  'extensions': counts, 'unparsed_files': errors}
    (output / 'PHP_MANUAL_PROVENANCE.json').write_text(json.dumps(provenance, indent=2, sort_keys=True) + '\n')
    (output / 'LICENSE-PHP-MANUAL').write_text('PHP extension documentation-derived declarations\nCopyright PHP Documentation Group.\nLicensed under Creative Commons Attribution 3.0 or later.\nhttps://creativecommons.org/licenses/by/3.0/\nSource: ' + SOURCE + '/tree/' + PIN + '\n\nOriginal legal notice (bookinfo.xml):\n' + (source / 'bookinfo.xml').read_text() + '\n')
    print(json.dumps({'extensions': len(counts), 'counts': counts, 'unparsed_files': len(errors)}, sort_keys=True))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    generate(args.source, args.output)
