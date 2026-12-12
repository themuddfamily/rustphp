#!/usr/bin/env python3
"""Copy pinned, first-party Redis and Xdebug extension API stubs unchanged.

Usage: php-first-party-stubs.py PHPREDIS_CHECKOUT XDEBUG_CHECKOUT OUTPUT_STAGE
These native extension build inputs are indexing fixtures, not executable PHP.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess

SOURCES = (
    ('redis', 'https://github.com/phpredis/phpredis',
     '4b2f460a81916fcca2323c10296f73eaff7e90e3', 'PHP-3.01',
     'LICENSE-PHPREDIS', ('redis.stub.php', 'redis_array.stub.php',
                          'redis_cluster.stub.php', 'redis_sentinel.stub.php')),
    ('xdebug', 'https://github.com/xdebug/xdebug',
     '61a5212380bbd6f4f173ac4b869ba43fc8f5168f', 'LicenseRef-Xdebug-1.03',
     'LICENSE-XDEBUG', ('php_xdebug.stub.php',)),
)


def generate(checkouts, output):
    provenance = []
    output.mkdir(parents=True, exist_ok=True)
    for checkout, (extension, url, pin, license_id, notice, files) in zip(checkouts, SOURCES):
        revision = subprocess.check_output(['git', '-C', str(checkout), 'rev-parse', 'HEAD'], text=True).strip()
        if revision != pin:
            raise SystemExit(f'Expected {url} {pin}, got {revision}')
        if (output / extension).exists():
            raise SystemExit(f'Refusing to replace existing {output / extension}')
        hashes = {}
        (output / extension).mkdir()
        for filename in files:
            source = checkout / filename
            target = output / extension / filename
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
    args = parser.parse_args()
    generate((args.phpredis, args.xdebug), args.output)
