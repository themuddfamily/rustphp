#!/usr/bin/env python3
"""Checks RustPHP.app's Info.plist. Prints STATUS<TAB>name<TAB>detail lines."""
import plistlib
import sys

plist = plistlib.load(open(sys.argv[1], 'rb'))
version = sys.argv[2].split('-')[0].split('+')[0]


def report(name, ok, detail=''):
    print(f"{'PASS' if ok else 'FAIL'}\tplist: {name}\t{detail}")


def expect(key, value):
    report(f'{key} = {value}', plist.get(key) == value, repr(plist.get(key)))


expect('CFBundleIdentifier', 'dev.rustphp.RustPHP')
expect('CFBundleExecutable', 'rustphp')
expect('CFBundleName', 'RustPHP')
expect('CFBundleIconFile', 'rustphp')
expect('CFBundlePackageType', 'APPL')
expect('CFBundleShortVersionString', version)
expect('CFBundleVersion', version)
expect('LSMinimumSystemVersion', '11.0')
expect('NSHighResolutionCapable', True)
expect('LSApplicationCategoryType', 'public.app-category.developer-tools')
types = {t for doc in plist.get('CFBundleDocumentTypes', []) for t in doc.get('LSItemContentTypes', [])}
for wanted in ('public.php-script', 'dev.rustphp.phtml', 'dev.rustphp.twig', 'public.json'):
    report(f'document type {wanted}', wanted in types, ' '.join(sorted(types)))
roles = {doc.get('CFBundleTypeRole') for doc in plist.get('CFBundleDocumentTypes', [])}
report('document types are Editor roles', roles == {'Editor'}, str(roles))
imported = {
    decl.get('UTTypeIdentifier'): decl.get('UTTypeTagSpecification', {}).get('public.filename-extension', [])
    for decl in plist.get('UTImportedTypeDeclarations', [])
}
report('imported type .phtml', imported.get('dev.rustphp.phtml') == ['phtml'], str(imported.get('dev.rustphp.phtml')))
report('imported type .twig', imported.get('dev.rustphp.twig') == ['twig'], str(imported.get('dev.rustphp.twig')))
text = open(sys.argv[1], encoding='utf-8').read()
report('no Python document types', 'python' not in text.lower() and '<string>py</string>' not in text)
