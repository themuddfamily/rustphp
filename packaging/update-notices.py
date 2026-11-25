#!/usr/bin/env python3
"""Regenerate exact retained resource notices, or fail on drift with --check.

Reads only repository source files; does not resolve dependencies or run tools.
"""
import argparse
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SOURCES = [
    ('Vendored eframe (MIT OR Apache-2.0)',
     'vendor/eframe/LICENSE-MIT'),
    ('Vendored eframe (alternative Apache license)',
     'vendor/eframe/LICENSE-APACHE'),
    ('Vendored egui_glow (MIT OR Apache-2.0)',
     'vendor/egui_glow/LICENSE-MIT'),
    ('Vendored egui_glow (alternative Apache license)',
     'vendor/egui_glow/LICENSE-APACHE'),
    ('typeshed snapshot provenance',
     'crates/rustphp-semantic/typeshed/THIRD_PARTY_REVISION'),
    ('typeshed license',
     'crates/rustphp-semantic/typeshed/LICENSE'),
    ('pycodestyle 2.14.0 — https://github.com/PyCQA/pycodestyle/tree/2.14.0',
     'crates/rustphp-analysis/resources/pycodestyle/LICENSE'),
    ('coverage.py 7.6.1 license',
     'crates/rustphp-run/src/coverage_vendor/LICENSE.txt'),
    ('coverage.py 7.6.1 notice',
     'crates/rustphp-run/src/coverage_vendor/NOTICE.txt'),
    ('tomli 2.0.1 license',
     'crates/rustphp-run/src/coverage_vendor/TOMLI-LICENSE'),
    ('reference-vendor Mono font license',
     'crates/rustphp-ui/assets/fonts/OFL.txt'),
    ('Noto Emoji font license',
     'crates/rustphp-ui/assets/fonts/OFL-NotoEmoji.txt'),
    ('Bundled TextMate grammars (PHP, Blade, Twig, HTML, CSS, JavaScript)',
     'crates/rustphp-textmate/grammars/NOTICE.txt'),
    ('reference-vendor reference-ide-stubs snapshot provenance',
     'crates/rustphp-index/reference-ide-stubs/THIRD_PARTY_REVISION'),
    ('reference-vendor reference-ide-stubs license (Apache-2.0)',
     'crates/rustphp-index/reference-ide-stubs/LICENSE'),
    ('php.ini directive documentation (php.ini-development, PHP License 3.01)',
     'crates/rustphp-project/data/NOTICE-php-ini.txt'),
    ('Composer JSON schema (MIT)',
     'crates/rustphp-packages/data/NOTICE-composer-schema.txt'),
    ('Spelling vocabulary provenance and notice',
     'crates/rustphp-spell/NOTICE.md'),
    ('reference-vendor/reference-ide-stubs license (spelling vocabulary)',
     'crates/rustphp-spell/reference-ide-STUBS-LICENSE'),
    ('Solarized palette license',
     'crates/rustphp-plugins/examples/solarized-theme/LICENSE.solarized'),
    ('Solarized palette provenance notice',
     'crates/rustphp-plugins/examples/solarized-theme/NOTICE.solarized'),
    ('Embedded dependency resource provenance and font copyright notices',
     'packaging/NOTICE-dependency-resources.txt'),
    ('epaint_default_fonts 0.36.2 — SIL Open Font License',
     'packaging/LICENSE-epaint-OFL.txt'),
    ('epaint_default_fonts 0.36.2 — Ubuntu Font Licence',
     'packaging/LICENSE-epaint-Ubuntu.txt'),
    ('epaint_default_fonts 0.36.2 — Hack and Bitstream Vera notices',
     'packaging/LICENSE-epaint-Hack.txt'),
    ('epaint_default_fonts 0.36.2 — emoji-icon-font MIT license',
     'packaging/LICENSE-epaint-emoji-icon.txt'),
    ('webpki-roots 1.0.12 — CDLA-Permissive-2.0',
     'packaging/LICENSE-webpki-roots.txt'),
    ('libbz2-rs-sys 0.2.6 — bzip2-1.0.6 license',
     'packaging/LICENSE-libbz2-rs-sys.txt'),
    ('borrow-or-share 0.2.4 — MIT No Attribution',
     'packaging/LICENSE-borrow-or-share.txt'),
    ('Native database client dependency additions',
     'packaging/NOTICE-native-database-dependencies.txt'),
]
HEADER = """RustPHP — bundled third-party resource notices
============================================

Generated from retained repository notices by packaging/update-notices.py.
This bundle preserves the texts below verbatim; headings identify their sources.
It covers the listed embedded resources, locally vendored GUI sources and native
database client dependency additions, not
an exhaustive Cargo dependency-license report. Dependency attribution review
and cargo-deny remain separate release checks. The Black test corpus is not a
runtime resource; its license/provenance remain beside the source fixtures.
Externally installed debugpy, Python packages, database servers and vendor ODBC
drivers are not bundled by this notice file. Native Rust database clients are
covered by the retained dependency supplement below.
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    expected = HEADER + "".join(
        "\n\n" + title + "\nSource: " + path + "\n" + "-" * 72 + "\n"
        + (ROOT / path).read_text(encoding="utf-8")
        for title, path in SOURCES
    )
    output = ROOT / "THIRD-PARTY-NOTICES.txt"
    if args.check:
        if not output.is_file() or output.read_text(encoding="utf-8") != expected:
            parser.exit(1, "Bundled notices are missing/stale; run packaging/update-notices.py\n")
    else:
        output.write_text(expected, encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
