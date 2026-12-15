#!/usr/bin/env python3
"""Copy pinned, first-party extension API stubs unchanged.

Usage: php-first-party-stubs.py PHPREDIS_CHECKOUT XDEBUG_CHECKOUT OUTPUT_STAGE
These native extension build inputs are indexing fixtures, not executable PHP.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import glob
import subprocess

SOURCES = (
    ('redis', 'https://github.com/phpredis/phpredis',
     '4b2f460a81916fcca2323c10296f73eaff7e90e3', 'PHP-3.01',
     'LICENSE-PHPREDIS', ('redis.stub.php', 'redis_array.stub.php',
                          'redis_cluster.stub.php', 'redis_sentinel.stub.php')),
    ('xdebug', 'https://github.com/xdebug/xdebug',
     '61a5212380bbd6f4f173ac4b869ba43fc8f5168f', 'LicenseRef-Xdebug-1.03',
     'LICENSE-XDEBUG', ('php_xdebug.stub.php',)),
    ('amqp', 'https://github.com/php-amqp/php-amqp',
     '45ffedcc3103930bca56ff4fc6fecab8786c5860', 'PHP-3.01',
     'LICENSE-AMQP', ('stubs/**/*.php',)),
    ('ast', 'https://github.com/nikic/php-ast',
     '208c2942859bc6f4e9a4dcb9ed82b4c1154447f2', 'BSD-3-Clause',
     'LICENSE-AST', ('ast_stub.php',)),
    ('msgpack', 'https://github.com/msgpack/msgpack-php',
     '4a6890850a9065f9a211951df4fc39c5a4c498ab', 'BSD-3-Clause',
     'LICENSE-MSGPACK', ('msgpack-stub.php',)),
    ('rdkafka', 'https://github.com/arnaud-lb/php-rdkafka',
     '1686d4b78657fb678488afa6d27c92e1a73a186b', 'MIT',
     'LICENSE-RDKAFKA', ('*.stub.php',)),
    ('brotli', 'https://github.com/kjdev/php-ext-brotli',
     '6d7ab948d8847e519f0234f96c25340b922457c5', 'MIT',
     'LICENSE-BROTLI', ('brotli.stub.php',)),
    ('zstd', 'https://github.com/kjdev/php-ext-zstd',
     '76542b4551a7d97a44924390b7a3b0bc56f8812d', 'MIT',
     'LICENSE-ZSTD', ('zstd.stub.php',)),
    ('opentelemetry', 'https://github.com/open-telemetry/opentelemetry-php-instrumentation',
     '55f23a9b4bb19cb8b6fdea02842ae92b547e4640', 'Apache-2.0',
     'LICENSE-OPENTELEMETRY', ('ext/opentelemetry.stub.php',)),
)


def generate(checkouts, output):
    provenance = []
    output.mkdir(parents=True, exist_ok=True)
    for checkout, (extension, url, pin, license_id, notice, files) in zip(checkouts, SOURCES):
        if checkout is None:
            continue
        revision = subprocess.check_output(['git', '-C', str(checkout), 'rev-parse', 'HEAD'], text=True).strip()
        if revision != pin:
            raise SystemExit(f'Expected {url} {pin}, got {revision}')
        if (output / extension).exists():
            raise SystemExit(f'Refusing to replace existing {output / extension}')
        hashes = {}
        (output / extension).mkdir()
        selected = sorted({path for pattern in files for path in
                           glob.glob(pattern, root_dir=checkout, recursive=True)})
        if not selected:
            raise SystemExit(f'No upstream stubs selected in {checkout}')
        for filename in selected:
            source = checkout / filename
            target = output / extension / filename
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
            hashes[f'{extension}/{filename}'] = hashlib.sha256(source.read_bytes()).hexdigest()
        shutil.copyfile(checkout / 'LICENSE', output / notice)
        provenance.append({'extension': extension, 'source': url, 'commit': pin,
                           'license': license_id, 'license_member': notice,
                           'changes': 'None; first-party native extension API stub files copied verbatim.',
                           'sha256': hashes})
    (output / 'PHP_FIRST_PARTY_PROVENANCE.json').write_text(
        json.dumps(provenance, sort_keys=True, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('phpredis', type=Path)
    parser.add_argument('xdebug', type=Path)
    parser.add_argument('output', type=Path)
    for extension, *_ in SOURCES[2:]:
        parser.add_argument('--' + extension, type=Path)
    args = parser.parse_args()
    generate([args.phpredis, args.xdebug, *(getattr(args, row[0]) for row in SOURCES[2:])], args.output)
