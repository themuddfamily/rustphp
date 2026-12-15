#!/usr/bin/env python3
"""Deterministically bundle php-src declarations; never read the replaced archive."""
import gzip
import hashlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile

PHPSTAN_PIN = 'd6bffbcc3afad4eb789240915e3690eefcc3e279'
PHP_SRC_PIN = '685e99655ae97c667950f7f7d176985958718f56'
GENERATOR_VERSION = '3'


def verify_checkout(path, revision):
    actual = subprocess.check_output(['git', '-C', str(path), 'rev-parse', 'HEAD'], text=True).strip()
    if actual != revision:
        raise ValueError(f'{path}: expected {revision}, got {actual}')
    if subprocess.check_output(['git', '-C', str(path), 'status', '--porcelain', '--untracked-files=no']):
        raise ValueError(f'{path}: source checkout has tracked modifications')


def destination(relative):
    parts = relative.parts
    if parts[0] == 'ext':
        if parts[1] == 'random' and relative.name in {
            'getrandmax.php', 'lcg_value.php', 'mt_getrandmax.php', 'mt_rand.php',
            'mt_srand.php', 'rand.php', 'random_bytes.php', 'random_int.php', 'srand.php',
        }:
            return Path('standard', 'random', *parts[2:])
        extension = {'spl': 'SPL', 'reflection': 'Reflection'}.get(parts[1], parts[1])
        return Path(extension, *parts[2:])
    if parts[0] == 'sapi' and len(parts) > 1:
        sapi = {'apache2handler': 'apache', 'fpm': 'fpm', 'phpdbg': 'phpdbg', 'litespeed': 'litespeed'}.get(parts[1])
        if sapi:
            return Path(sapi, *parts[2:])
    if parts[0] in ('Zend', 'main', 'sapi'):
        return Path('Core', *parts)
    raise ValueError(f'Unexpected upstream stub directory: {relative}')


def build(phpstan, php_src, manual, redis, xdebug, amqp, ast, msgpack, rdkafka, brotli, zstd, opentelemetry, php74, out):
    verify_checkout(phpstan, PHPSTAN_PIN)
    verify_checkout(php_src, PHP_SRC_PIN)
    members = {}
    for source in sorted((phpstan / 'stubs').rglob('*.php')):
        members[str(destination(source.relative_to(phpstan / 'stubs')))] = source.read_bytes()
    # phpstan's extractor omits global constants. Supplement only top-level
    # const declarations from official stable PHP 8.5.0 stubs.
    # Keep original expressions, including UNKNOWN placeholders, and @var docs.
    constants = 0
    for source in sorted(php_src.rglob('*.stub.php')):
        relative = source.relative_to(php_src)
        if relative.parts[0] not in ('ext', 'Zend', 'main', 'sapi') or any(part in relative.parts for part in ('zend_test', 'dl_test', 'tests')):
            continue
        extracted = json.loads(subprocess.check_output(
            ['php', str(Path(__file__).with_name('php-stub-constants.php'))], input=source.read_bytes()))
        declarations = []
        seen = set()
        for item in extracted:
            namespace, doc, declaration = item['namespace'], item['doc'], item['declaration']
            name = declaration.split('=', 1)[0].strip()
            if (namespace, name) in seen:
                continue
            seen.add((namespace, name))
            body = (doc + '\n' if doc else '') + declaration
            declarations.append('namespace ' + namespace + ' {\n' + body + '\n}')
        if declarations:
            target = destination(relative).with_suffix('.constants.php')
            members[str(target)] = ('<?php\n\n' + '\n\n'.join(declarations) + '\n').encode()
            constants += len(declarations)
    members['superglobals/superglobals.php'] = b'''<?php
/** @var array<string, mixed> */ $GLOBALS = [];
/** @var array<string, mixed> */ $_SERVER = [];
/** @var array<string, mixed> */ $_GET = [];
/** @var array<string, mixed> */ $_POST = [];
/** @var array<string, mixed> */ $_FILES = [];
/** @var array<string, mixed> */ $_COOKIE = [];
/** @var array<string, mixed> */ $_SESSION = [];
/** @var array<string, mixed> */ $_REQUEST = [];
/** @var array<string, string> */ $_ENV = [];
/** @var list<string> */ $argv = [];
/** @var int */ $argc = 0;
'''
    members['meta/attributes/Attributes.php'] = b'''<?php
namespace RustPHP\\Stub;
#[\\Attribute(\\Attribute::TARGET_ALL)] class Deprecated { public function __construct(?string $reason = null, ?string $since = null, ?string $replacement = null) {} }
#[\\Attribute(\\Attribute::TARGET_ALL)] class Pure {}
#[\\Attribute(\\Attribute::TARGET_ALL)] class ArrayShape { public function __construct(array $shape) {} }
#[\\Attribute(\\Attribute::TARGET_ALL)] class ExpectedValues { public function __construct(array $values = [], array $flags = []) {} }
#[\\Attribute(\\Attribute::TARGET_ALL)] class NoReturn {}
#[\\Attribute(\\Attribute::TARGET_ALL)] class Language { public function __construct(string $language) {} }
'''
    members['meta/attributes/internal/PhpVersion.php'] = b'''<?php
namespace RustPHP\\Stub\\Internal;
#[\\Attribute(\\Attribute::TARGET_ALL)] class PhpVersion { public function __construct(?string $from = null, ?string $to = null) {} }
'''
    members['LICENSE'] = (b'PHPStan php-8-stubs: MIT license\n\n' + (phpstan / 'LICENSE').read_bytes()
                          + b'\n\nPHP-derived declarations: PHP License 3.01\n\n' + (phpstan / 'stubs/LICENSE').read_bytes()
                          + b'\n\nOfficial PHP 8.5.0 source license\n\n' + (php_src / 'LICENSE').read_bytes()
                          + b'\nRustPHP-authored metadata and superglobal declarations: project Apache-2.0 license.\n')
    verify_checkout(manual, 'ee9166267b0e0313b1ccddc97f50065f26f44136')
    with tempfile.TemporaryDirectory(dir=out.parent) as staging:
        stage = Path(staging)
        for name in members:
            if name.endswith('.php'):
                (stage / name.split('/')[0]).mkdir(exist_ok=True)
        subprocess.run(['python3', str(Path(__file__).with_name('php-manual-stubs.py')), str(manual), str(stage)], check=True, stdout=subprocess.DEVNULL)
        verify_checkout(redis, '4b2f460a81916fcca2323c10296f73eaff7e90e3')
        verify_checkout(xdebug, '61a5212380bbd6f4f173ac4b869ba43fc8f5168f')
        extra = [
            ('amqp', amqp, '45ffedcc3103930bca56ff4fc6fecab8786c5860'),
            ('ast', ast, '208c2942859bc6f4e9a4dcb9ed82b4c1154447f2'),
            ('msgpack', msgpack, '4a6890850a9065f9a211951df4fc39c5a4c498ab'),
            ('rdkafka', rdkafka, '1686d4b78657fb678488afa6d27c92e1a73a186b'),
            ('brotli', brotli, '6d7ab948d8847e519f0234f96c25340b922457c5'),
            ('zstd', zstd, '76542b4551a7d97a44924390b7a3b0bc56f8812d'),
            ('opentelemetry', opentelemetry, '55f23a9b4bb19cb8b6fdea02842ae92b547e4640'),
        ]
        command = ['python3', str(Path(__file__).with_name('php-first-party-stubs.py')), str(redis), str(xdebug), str(stage)]
        for name, checkout, pin in extra:
            verify_checkout(checkout, pin)
            command.extend(['--' + name, str(checkout)])
        subprocess.run(command, check=True, stdout=subprocess.DEVNULL)
        for short_name in ('ArrayAccess', 'Generator', 'Traversable', 'Iterator', 'IteratorAggregate', 'strlen'):
            relative = 'Core/Zend/' + short_name + '.php'
            target = stage / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(members[relative])
        subprocess.run(['python3', str(Path(__file__).with_name('php-core-stub-docs.py')), str(stage)], check=True, stdout=subprocess.DEVNULL)
        for source in sorted(stage.rglob('*')):
            if source.is_file():
                members[source.relative_to(stage).as_posix()] = source.read_bytes()
    members['LICENSE'] += b'\n\nPHP manual-derived supplemental declarations\n\n' + members['LICENSE-PHP-MANUAL']
    members['LICENSE'] += b'\n\n' + members['LICENSE-PHPREDIS'] + b'\n\n' + members['LICENSE-XDEBUG']
    verify_checkout(php74, 'dca8d5565b947270a29f232bc54efd9df3b92b94')
    from importlib.machinery import SourceFileLoader
    historical = SourceFileLoader('php_historical_stubs', str(Path(__file__).with_name('php-historical-stubs.py'))).load_module()
    historical.apply(php74, members)
    members['LICENSE'] += b'\n\n' + members['LICENSE-PHP74']
    for license_name in ('LICENSE-AMQP', 'LICENSE-AST', 'LICENSE-MSGPACK', 'LICENSE-BROTLI', 'LICENSE-ZSTD', 'LICENSE-OPENTELEMETRY', 'LICENSE-RDKAFKA'):
        members['LICENSE'] += b'\n\n' + members[license_name]
    digest = hashlib.sha256()
    for name, content in sorted(members.items()):
        digest.update(name.encode() + b'\0' + content + b'\0')
    bundle_id = f'php-src-v{GENERATOR_VERSION}-{digest.hexdigest()}'
    revision = f'''Bundled PHP runtime declarations: independent php-src-derived sources.
PHPStan php-8-stubs: https://github.com/phpstan/php-8-stubs
Commit: {PHPSTAN_PIN}
Upstream extractor: extractor/extract.php; upstream .github/workflows/update.yml
extracts official php/php-src PHP 8.0 through 8.6 branches. Declaration PHP files
retain signatures, with independent historical/metadata corrections documented in
PHP_HISTORICAL_PROVENANCE.json and RUSTPHP_CORE_DOCS_PROVENANCE.json, with Zend/main/CLI/CGI mapped under Core and ext/<name> under <name>.
SAPI selector roots preserve previous catalog names: apache2handler -> apache,
fpm -> fpm, phpdbg -> phpdbg, litespeed -> litespeed. These are SAPI selectors,
not extension_loaded() module identifiers.
Version attributes preserve availability, including unreleased PHP 8.6 symbols.
Historical PHP source: php-7.4.33 at dca8d5565b947270a29f232bc54efd9df3b92b94.
Canonical extension roots: spl -> SPL; reflection -> Reflection.
Legacy global random functions retain always-on standard/random grouping;
Random namespace classes remain in the random extension root.
Official PHP source: https://github.com/php/php-src
Tag: php-8.5.0; commit: {PHP_SRC_PIN}
Global constants: {constants}, extracted from top-level .stub.php declarations;
conditional duplicate names collapse to the first declaration in each input file.
Supplemental PHP extension declarations: official PHP Documentation Group,
https://github.com/php/doc-extensions at ee9166267b0e0313b1ccddc97f50065f26f44136.
DocBook API synopses transformed by scripts/php-manual-stubs.py with
one declaration per function or method with alternate signatures in @overload,
refpurpose summaries, class relationships, properties, and class and global
constant declarations (null placeholders for values).
Coverage and attribution: archive PHP_MANUAL_PROVENANCE.json.
First-party extension declarations (unchanged source stubs):
https://github.com/phpredis/phpredis at 4b2f460a81916fcca2323c10296f73eaff7e90e3;
https://github.com/xdebug/xdebug at 61a5212380bbd6f4f173ac4b869ba43fc8f5168f.
Additional first-party sources, unchanged declarations:
https://github.com/php-amqp/php-amqp at 45ffedcc3103930bca56ff4fc6fecab8786c5860;
https://github.com/nikic/php-ast at 208c2942859bc6f4e9a4dcb9ed82b4c1154447f2;
https://github.com/msgpack/msgpack-php at 4a6890850a9065f9a211951df4fc39c5a4c498ab;
https://github.com/arnaud-lb/php-rdkafka at 1686d4b78657fb678488afa6d27c92e1a73a186b.
https://github.com/kjdev/php-ext-brotli at 6d7ab948d8847e519f0234f96c25340b922457c5 (MIT).
https://github.com/kjdev/php-ext-zstd at 76542b4551a7d97a44924390b7a3b0bc56f8812d (MIT).
https://github.com/open-telemetry/opentelemetry-php-instrumentation at 55f23a9b4bb19cb8b6fdea02842ae92b547e4640 (Apache-2.0).
Licenses: PHP-3.01 (AMQP), BSD-3-Clause (ast, msgpack), MIT (rdkafka).
First-party provenance: archive PHP_FIRST_PARTY_PROVENANCE.json.
Additional licenses: PHP-3.01 (phpredis), Xdebug License 1.03 (Xdebug).
Licenses: MIT (PHPStan), PHP-3.01 (PHP-derived declarations),
CC-BY-3.0-or-later (PHP manual-derived declarations). Full notices and
copyrights are retained in archive LICENSE. RustPHP authors metadata/superglobals.
No declarations from the replaced reference-IDE stubs are inputs to this bundle.
Generator: scripts/update-php-stubs.sh + scripts/build-php-stubs.py, version {GENERATOR_VERSION}.
Bundle ID: {bundle_id}
'''
    members['THIRD_PARTY_REVISION'] = revision.encode()
    out.mkdir(parents=True, exist_ok=True)
    (out / 'REVISION').write_text(revision)
    (out / 'BUNDLE_ID').write_text(bundle_id + '\n')
    with (out / 'php-stubs.tar.gz').open('wb') as raw:
        with gzip.GzipFile(filename='', mode='wb', fileobj=raw, mtime=0, compresslevel=9) as compressed:
            with tarfile.open(mode='w', fileobj=compressed, format=tarfile.USTAR_FORMAT) as archive:
                for name, content in sorted(members.items()):
                    info = tarfile.TarInfo(name)
                    info.size = len(content)
                    info.mode = 0o644
                    info.mtime = 0
                    archive.addfile(info, io.BytesIO(content))
    print(f'Bundled {len(members)} members, {constants} constants; {bundle_id}')


if __name__ == '__main__':
    build(*(Path(arg) for arg in sys.argv[1:]))
