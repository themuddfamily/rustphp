#!/usr/bin/env python3
"""Offline first-release asset gate; does not build, tag, upload or publish."""
import argparse
import hashlib
import re
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def validate(directory, version):
    errors = []
    expected = {f'rustphp-{version}-linux-{arch}.tar.gz' for arch in ('x86_64', 'aarch64')}
    expected |= {f'rustphp-{version}-windows-{arch}-setup.exe' for arch in ('x86_64', 'arm64')}
    expected.add(f'RustPHP-{version}-universal.dmg')
    files = {}
    for path in directory.iterdir():
        if path.is_symlink() or not path.is_file():
            errors.append(f'expected a regular file: {path.name}')
        else:
            files[path.name] = path
    errors.extend(f'missing updater asset: {name}' for name in sorted(expected - files.keys()))
    index = files.get('SHA256SUMS')
    entries = {}
    if index is None:
        return errors + ['missing SHA256SUMS']
    for line in index.read_text(encoding='utf-8').splitlines():
        match = re.fullmatch(r'([0-9a-f]{64})  ([^/\\]+)', line)
        if not match or match[2] in {'.', '..', 'SHA256SUMS'}:
            errors.append(f'invalid checksum line: {line!r}')
            continue
        digest, name = match.groups()
        if name in entries:
            errors.append(f'duplicate checksum: {name}')
        entries[name] = digest
    for name, path in files.items():
        if name == 'SHA256SUMS':
            continue
        if path.stat().st_size == 0:
            errors.append(f'empty asset: {name}')
        with path.open('rb') as stream:
            digest = hashlib.file_digest(stream, 'sha256').hexdigest()
        if entries.get(name) != digest:
            errors.append(f'missing or mismatched checksum: {name}')
    errors.extend(f'checksum references absent asset: {name}' for name in entries.keys() - files.keys())
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path, help='flat directory of exactly the intended upload assets')
    args = parser.parse_args()
    version = tomllib.loads((ROOT / 'Cargo.toml').read_text())['workspace']['package']['version']
    errors = validate(args.directory, version)
    for error in errors:
        print(error)
    if not errors:
        print(f'v{version}: asset names and SHA256SUMS pass; signing and platform acceptance require separate evidence')
    return bool(errors)


if __name__ == '__main__':
    raise SystemExit(main())
