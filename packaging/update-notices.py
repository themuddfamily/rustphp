#!/usr/bin/env python3
"""Regenerate the bundled third-party notices.

Two outputs:

* THIRD-PARTY-NOTICES.txt (tracked): every retained repository notice, verbatim, except the
  licence texts that travel inside bundled archives (the PHP stubs archive carries its own
  LICENSE and provenance). `--check` fails when it is missing or stale.
* `--packaged [OUT]`: the notices that packages ship — the tracked text plus every licence and
  provenance member read from the bundled archives. Every package build writes this file and
  installs it as THIRD-PARTY-NOTICES.txt (deb, rpm, tar.gz, AppImage, Flatpak, Snap, MSI, MSIX,
  Inno Setup, portable ZIP, macOS app).

Reads only repository files and archives; does not resolve dependencies or run tools.
"""
import argparse
import sys
import tarfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TRACKED = "THIRD-PARTY-NOTICES.txt"
# Default location of the packaged notices; ignored by Git (packaging/generated/.gitignore).
# The deb and rpm metadata in crates/rustphp/Cargo.toml install it from here.
PACKAGED_DEFAULT = "packaging/generated/THIRD-PARTY-NOTICES.txt"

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
    # FONTS: the bundled font licences are inserted here (see bundled_fonts()).
    ('Bundled TextMate grammars (PHP, Blade, Twig, HTML, CSS, JavaScript)',
     'crates/rustphp-textmate/grammars/NOTICE.txt'),
    ('php.ini directive documentation (php.ini-development, PHP License 3.01)',
     'crates/rustphp-project/data/NOTICE-php-ini.txt'),
    ('Composer JSON schema (MIT)',
     'crates/rustphp-packages/data/NOTICE-composer-schema.txt'),
    ('Spelling vocabulary provenance and notice',
     'crates/rustphp-spell/NOTICE.md'),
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
FONTS_AT = 10  # index in SOURCES where the font licences go (after tomli)
FONTS_DIR = 'crates/rustphp-ui/assets/fonts'
FONT_SUFFIXES = ('.ttf', '.otf', '.ttc', '.woff', '.woff2')
# The PHP stubs: the one .tar.gz in a folder of rustphp-index. Its top-level LICENSE / NOTICE /
# provenance members are the stubs' notices.
STUBS_PARENT = 'crates/rustphp-index'
ARCHIVE_NOTICE_PREFIXES = ('LICENSE', 'LICENCE', 'NOTICE', 'COPYING', 'THIRD_PARTY_REVISION',
                           'PHP_MANUAL_PROVENANCE', 'PHP_FIRST_PARTY_PROVENANCE',
                           'PHP_HISTORICAL_PROVENANCE', 'RUSTPHP_CORE_DOCS_PROVENANCE')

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

ARCHIVED_NOTE = """

Bundled PHP stubs (multiple licences)
Source: {archive}
------------------------------------------------------------------------
The PHP stubs that RustPHP bundles for the standard library and extensions are
independently sourced from phpstan/php-8-stubs and php-src (MIT / PHP-3.01),
PHP manual synopses (CC-BY-3.0-or-later), and first-party extension sources:
phpredis/AMQP (PHP-3.01), Xdebug (Xdebug License 1.03), ast/msgpack
(BSD-3-Clause), and rdkafka (MIT). RustPHP authors metadata/superglobals.
Their full LICENSE and LICENSE-* texts, THIRD_PARTY_REVISION and JSON provenance
files are shipped inside the stubs archive itself and are reproduced in full in
the THIRD-PARTY-NOTICES.txt of every RustPHP package (generated at packaging
time by `packaging/update-notices.py --packaged`). The spelling vocabulary's
PHP API names are derived from the same bundle with these source attributions.
"""

# Names that must not appear in the tracked notices. Stored encoded so that this script stays
# free of them as well.
_FORBIDDEN = tuple(bytes.fromhex(h).decode() for h in ('70687073746f726d', '6a6574627261696e73'))


def bundled_fonts():
    """(title, path) of every licence file beside the bundled fonts, sorted by name."""
    folder = ROOT / FONTS_DIR
    if not folder.is_dir():
        return []
    licences = sorted(p for p in folder.iterdir() if p.is_file() and p.suffix.lower() not in FONT_SUFFIXES)
    return [(f'Bundled font licence ({p.name})', p.relative_to(ROOT).as_posix()) for p in licences]


def stubs_archive():
    """The PHP stubs archive (repository-relative path), or None."""
    found = sorted(
        p for p in (ROOT / STUBS_PARENT).glob('*/*.tar.gz')
        if p.parent.name not in ('tests', 'examples', 'src')
    )
    if len(found) > 1:
        raise SystemExit(f"update-notices: several stub archives under {STUBS_PARENT}")
    return found[0].relative_to(ROOT).as_posix() if found else None


def archive_notices(archive):
    """(member name, text) of the licence/provenance members at an archive's top level."""
    out = []
    with tarfile.open(ROOT / archive, 'r:gz') as tar:
        for member in tar.getmembers():
            name = member.name.removeprefix('./')
            if member.isfile() and '/' not in name and name.upper().startswith(ARCHIVE_NOTICE_PREFIXES):
                out.append((name, tar.extractfile(member).read().decode('utf-8')))
    return sorted(out)


def section(title, source, text):
    return "\n\n" + title + "\nSource: " + source + "\n" + "-" * 72 + "\n" + text


def tracked_text():
    sources = SOURCES[:FONTS_AT] + bundled_fonts() + SOURCES[FONTS_AT:]
    text = HEADER + "".join(
        section(title, path, (ROOT / path).read_text(encoding="utf-8")) for title, path in sources
    )
    archive = stubs_archive()
    if archive:
        text += ARCHIVED_NOTE.format(archive=archive)
    return text


def packaged_text():
    text = tracked_text()
    archive = stubs_archive()
    if archive:
        notices = archive_notices(archive)
        if not any(name.upper().startswith(('LICENSE', 'LICENCE')) for name, _ in notices):
            raise SystemExit(f"update-notices: {archive} carries no LICENSE; cannot ship the stubs licence")
        for name, body in notices:
            text += section(f'Bundled PHP stubs — {name}', f'{archive} ({name})', body)
    return text


def vendor_names(text):
    lower = text.lower()
    return [word for word in _FORBIDDEN if word in lower]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="fail when THIRD-PARTY-NOTICES.txt is stale")
    parser.add_argument("--packaged", nargs="?", const=PACKAGED_DEFAULT, metavar="OUT",
                        help=f"write the packaged notices to OUT (default {PACKAGED_DEFAULT}) and print its path")
    args = parser.parse_args()
    expected = tracked_text()
    if vendor_names(expected):
        parser.exit(1, "update-notices: a tracked notice source names a vendor; ship that notice "
                       "inside its archive instead\n")
    if args.packaged:
        out = Path(args.packaged)
        out = out if out.is_absolute() else ROOT / out
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(packaged_text(), encoding="utf-8", newline="\n")
        print(out)
        return 0
    output = ROOT / TRACKED
    if args.check:
        if not output.is_file() or output.read_text(encoding="utf-8") != expected:
            parser.exit(1, "Bundled notices are missing/stale; run packaging/update-notices.py\n")
    else:
        output.write_text(expected, encoding="utf-8", newline="\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
