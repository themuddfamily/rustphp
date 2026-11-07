#!/usr/bin/env python3
"""Prepares pinned PHP corpus inputs for php_corpus_admission.py.

Two producers, both writing the membership schemas the admission tool reads:

  php-src  --ref <40-hex commit> --out DIR
      Downloads the php-src tree at that commit (GitHub codeload tarball),
      keeps every tests/**/*.phpt under DIR/original-phpt/ and extracts its
      --FILE-- (or --FILEEOF--) section to DIR/php/<phpt>.php. Writes
      DIR/membership.jsonl rows: status=extracted with the extracted bytes and
      SHA-256, or omitted_external_file / omitted_no_file_section with the
      original PHPT bytes and SHA-256.

  packagist --pins qa/php-corpus/packagist-sample.json --out DIR
  packagist --top N --write-pins FILE --out DIR
      Downloads each pinned package version's dist zip (Packagist metadata,
      the dist reference is recorded), keeps its *.php/*.phtml/*.inc files and
      license files under DIR/<vendor>/<package>/, and writes
      DIR/retained.jsonl rows (kind=php|license, path relative to DIR, size,
      sha256, rank, package, version, reference). `--top N` resolves the
      Packagist popularity ranking to the newest stable versions first and
      writes those pins.

Downloads are data: archives are unpacked with path/size checks, nothing in
them is executed, and no Composer is involved. Run with `python3 -I`.
"""
from __future__ import annotations

import argparse
import hashlib
import io
import json
import re
import tarfile
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path, PurePosixPath

HEX40 = re.compile(r"[0-9a-f]{40}")
SOURCE_SUFFIXES = {".php", ".phtml", ".inc"}
LICENSE = re.compile(r"^(licen[cs]e|copying)(\.(md|txt|rst))?$", re.I)
MAX_DOWNLOAD = 512 * 1024 * 1024
MAX_MEMBER = 16 * 1024 * 1024
USER_AGENT = "RustPHP-corpus-prepare (https://github.com/themuddfamily)"


def require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def fetch(url: str, limit: int = MAX_DOWNLOAD) -> bytes:
    parsed = urllib.parse.urlsplit(url)
    require(parsed.scheme == "https" and parsed.hostname, f"HTTPS only: {url}")
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(request, timeout=120) as response:
        data = response.read(limit + 1)
    require(len(data) <= limit, f"download exceeds {limit} bytes: {url}")
    return data


def safe_member(name: str, strip: int) -> PurePosixPath | None:
    path = PurePosixPath(name)
    require(not path.is_absolute() and ".." not in path.parts and "\\" not in name,
            f"unsafe archive member: {name}")
    parts = path.parts[strip:]
    return PurePosixPath(*parts) if parts else None


def write_new(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("xb") as stream:
        stream.write(data)


# --- php-src -------------------------------------------------------------

SECTION = re.compile(rb"^--([A-Z_]+)--[ \t]*\r?$", re.M)


def phpt_file_section(data: bytes) -> tuple[str, bytes | None]:
    """(status, PHP source) of a PHPT: the FILE/FILEEOF section, or why not."""
    sections: dict[str, bytes] = {}
    matches = list(SECTION.finditer(data))
    for index, match in enumerate(matches):
        start = match.end() + 1 if data[match.end():match.end() + 1] == b"\n" else match.end()
        end = matches[index + 1].start() if index + 1 < len(matches) else len(data)
        sections.setdefault(match.group(1).decode(), data[start:end])
    if "FILE_EXTERNAL" in sections:
        return "omitted_external_file", None
    if "FILEEOF" in sections:
        # FILEEOF: the section without its trailing newline.
        return "extracted", sections["FILEEOF"].rstrip(b"\r\n")
    if "FILE" in sections:
        return "extracted", sections["FILE"]
    return "omitted_no_file_section", None


def prepare_php_src(ref: str, out: Path) -> dict:
    require(HEX40.fullmatch(ref) is not None, "php-src --ref must be a 40-hex commit")
    out.mkdir(parents=True, exist_ok=False)
    url = f"https://codeload.github.com/php/php-src/tar.gz/{ref}"
    archive = fetch(url)
    counts: dict[str, int] = {}
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar, \
            (out / "membership.jsonl").open("x", encoding="utf-8") as membership:
        for member in tar:
            if not member.isfile() or not member.name.endswith(".phpt"):
                continue
            relative = safe_member(member.name, 1)
            if relative is None or member.size > MAX_MEMBER:
                continue
            source = tar.extractfile(member)
            require(source is not None, f"unreadable {member.name}")
            data = source.read()
            write_new(out / "original-phpt" / relative, data)
            status, php = phpt_file_section(data)
            row = {"phpt": str(relative), "status": status}
            if php is None:
                row.update(original_bytes=len(data), original_sha256=sha256(data))
            else:
                output = PurePosixPath("php") / f"{relative}.php"
                write_new(out / output, php)
                row.update(output=str(output), source_bytes=len(php), source_sha256=sha256(php))
            counts[status] = counts.get(status, 0) + 1
            membership.write(json.dumps(row, ensure_ascii=False) + "\n")
    provenance = {
        "corpus": "php-src tests (PHPT --FILE-- sections)",
        "source_url": "https://github.com/php/php-src",
        "source_reference": ref,
        "archive_url": url,
        "archive_sha256": sha256(archive),
        "counts": counts,
    }
    (out / "PROVENANCE.json").write_text(json.dumps(provenance, indent=2) + "\n")
    return provenance


# --- Packagist -----------------------------------------------------------

def stable(version: str) -> bool:
    return re.fullmatch(r"v?\d+(\.\d+)*", version) is not None


def resolve_top(count: int, skipped: list[dict] | None = None) -> list[dict]:
    """The `count` most popular packages with a stable zip dist. Packages
    without one (metapackages, dev-only, unreadable metadata) are left out and,
    when `skipped` is given, recorded there instead of aborting the run."""
    pins = []
    page = 1
    while len(pins) < count:
        data = json.loads(fetch(f"https://packagist.org/explore/popular.json?per_page=100&page={page}", 8 << 20))
        packages = data.get("packages", [])
        require(packages, "Packagist popularity listing ended early")
        for entry in packages:
            if len(pins) >= count:
                break
            name = entry["name"]
            try:
                meta = json.loads(fetch(f"https://repo.packagist.org/p2/{name}.json", 64 << 20))
            except (ValueError, OSError, json.JSONDecodeError) as error:
                if skipped is None:
                    raise
                skipped.append({"package": name, "reason": f"metadata: {error}"})
                continue
            versions = meta.get("packages", {}).get(name, [])
            release = next((v for v in versions if stable(v.get("version", ""))
                            and (v.get("dist") or {}).get("type") == "zip"), None)
            if release is None:
                if skipped is not None:
                    skipped.append({"package": name, "reason": "no stable zip dist"})
                continue
            dist = release["dist"]
            pins.append({"rank": len(pins) + 1, "package": name, "version": release["version"],
                         "reference": dist.get("reference"), "url": dist["url"]})
        page += 1
    return pins


def prepare_packagist(pins: list[dict], out: Path, skip_failed: bool = False,
                      skipped: list[dict] | None = None) -> dict:
    out.mkdir(parents=True, exist_ok=False)
    totals = {"packages": 0, "php": 0, "license": 0}
    archives = {}
    failed = []
    with (out / "retained.jsonl").open("x", encoding="utf-8") as retained:
        for pin in pins:
            name = pin["package"]
            require(re.fullmatch(r"[a-z0-9_.-]+/[a-z0-9_.-]+", name) is not None, f"bad package name {name}")
            try:
                archive = fetch(pin["url"])
                zipfile.ZipFile(io.BytesIO(archive)).close()
            except (ValueError, OSError, zipfile.BadZipFile) as error:
                if not skip_failed:
                    raise
                failed.append({"package": name, "version": pin["version"], "reason": str(error)})
                continue
            archives[name] = sha256(archive)
            with zipfile.ZipFile(io.BytesIO(archive)) as bundle:
                names = [info for info in bundle.infolist() if not info.is_dir()]
                # GitHub zipballs wrap everything in one top-level folder.
                tops = {PurePosixPath(info.filename).parts[0] for info in names}
                strip = 1 if len(tops) == 1 and all(len(PurePosixPath(i.filename).parts) > 1 for i in names) else 0
                for info in names:
                    relative = safe_member(info.filename, strip)
                    if relative is None or info.file_size > MAX_MEMBER:
                        continue
                    if (info.external_attr >> 16) & 0o170000 == 0o120000:
                        continue  # symlink entry
                    suffix = relative.suffix.lower()
                    if suffix in SOURCE_SUFFIXES:
                        kind = "php"
                    elif len(relative.parts) == 1 and LICENSE.match(relative.name):
                        kind = "license"
                    else:
                        continue
                    data = bundle.read(info)
                    path = PurePosixPath(name) / relative
                    write_new(out / path, data)
                    retained.write(json.dumps({
                        "kind": kind, "path": str(path), "size": len(data), "sha256": sha256(data),
                        "rank": pin["rank"], "package": name, "version": pin["version"],
                        "reference": pin["reference"],
                    }, ensure_ascii=False) + "\n")
                    totals[kind] += 1
            totals["packages"] += 1
    provenance = {"corpus": "top Packagist packages (dist zips)", "pins": pins,
                  "archive_sha256": archives, "counts": totals}
    if skip_failed or skipped:
        provenance["download_failed"] = failed
        provenance["resolution_skipped"] = skipped or []
    (out / "PROVENANCE.json").write_text(json.dumps(provenance, indent=2) + "\n")
    return provenance


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    php_src = sub.add_parser("php-src")
    php_src.add_argument("--ref", required=True)
    php_src.add_argument("--out", type=Path, required=True)
    packagist = sub.add_parser("packagist")
    packagist.add_argument("--pins", type=Path)
    packagist.add_argument("--top", type=int)
    packagist.add_argument("--write-pins", type=Path)
    packagist.add_argument("--out", type=Path, required=True)
    packagist.add_argument("--skip-failed", action="store_true",
                           help="record unresolvable or undownloadable packages instead of aborting")
    args = parser.parse_args()
    if args.command == "php-src":
        result = prepare_php_src(args.ref, args.out.absolute())
    else:
        skipped = [] if args.skip_failed else None
        if args.pins:
            pins = json.loads(args.pins.read_text())["packages"]
        else:
            require(args.top and args.top > 0, "--pins or --top N required")
            pins = resolve_top(args.top, skipped)
            if args.write_pins:
                args.write_pins.write_text(json.dumps({
                    "format": "rustphp-packagist-sample-v1",
                    "source": "https://packagist.org/explore/popular.json",
                    "packages": pins}, indent=2) + "\n")
        result = prepare_packagist(pins, args.out.absolute(), args.skip_failed, skipped)
    print(json.dumps({k: v for k, v in result.items() if k not in ("pins", "archive_sha256")}, indent=2))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError, json.JSONDecodeError, tarfile.TarError, zipfile.BadZipFile) as error:
        raise SystemExit(f"PHP corpus preparation: {error}") from error
