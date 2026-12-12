#!/usr/bin/env python3
"""Renders every RustPHP icon from the one source logo, packaging/linux/rustphp.svg.

    python3 packaging/generate-icons.py           # rewrite the committed icons
    python3 packaging/generate-icons.py --check   # exit 1 when a committed icon is missing

Needs ImageMagick 7 (`magick`, its built-in MSVG renderer is enough) and Pillow. The outputs
are committed, so package builds need neither tool; run this again after the logo changes:

* packaging/linux/icons/hicolor/<N>x<N>/apps/rustphp.png  Linux icon theme sizes (the .deb,
  .rpm, AppImage, Snap and Flatpak install them next to the scalable SVG)
* packaging/windows/rustphp.ico                          16-256 px, for the installers and
  the Explorer file types
* packaging/macos/rustphp.icns                           16-1024 px, Contents/Resources of
  RustPHP.app (build-app.sh)
* crates/rustphp-ui/assets/icons/rustphp-256.png         the window icon and About dialog
* packaging/windows/msix/Assets/*.png                    via msix/generate-assets.py

The master is rendered once at 1024 px and downscaled with Lanczos; the result does not
depend on the renderer's own scaling, so repeated runs give the same pixels.
"""
import argparse
import importlib.util
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
SVG = ROOT / "packaging/linux/rustphp.svg"
HICOLOR = ROOT / "packaging/linux/icons/hicolor"
ICO = ROOT / "packaging/windows/rustphp.ico"
ICNS = ROOT / "packaging/macos/rustphp.icns"
UI_ICON = ROOT / "crates/rustphp-ui/assets/icons/rustphp-256.png"
MSIX = ROOT / "packaging/windows/msix/generate-assets.py"

HICOLOR_SIZES = (16, 22, 24, 32, 48, 64, 128, 256, 512)
ICO_SIZES = (16, 20, 24, 32, 40, 48, 64, 128, 256)
ICNS_SIZES = (16, 32, 64, 128, 256, 512, 1024)


def outputs() -> list[Path]:
    paths = [HICOLOR / f"{n}x{n}/apps/rustphp.png" for n in HICOLOR_SIZES]
    return paths + [ICO, ICNS, UI_ICON]


def master() -> Image.Image:
    magick = shutil.which("magick")
    if not magick:
        sys.exit("generate-icons: ImageMagick 7 (`magick`) is required")
    with tempfile.TemporaryDirectory() as tmp:
        png = Path(tmp) / "logo.png"
        subprocess.run(
            [magick, "-background", "none", "-density", "1536", str(SVG),
             "-resize", "1024x1024", "-depth", "8", str(png)],
            check=True,
        )
        return Image.open(png).convert("RGBA").copy()


def sized(logo: Image.Image, n: int) -> Image.Image:
    return logo.resize((n, n), Image.LANCZOS)


def save_png(image: Image.Image, path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    # No timestamps or text chunks: the bytes depend on the pixels only.
    image.save(path, optimize=True)
    print(f"{path.relative_to(ROOT)}: {image.width}x{image.height}")


def add_small_icns_entries() -> None:
    """Adds the 16 px and 32 px entries (icp4, icp5) that Pillow's ICNS writer leaves out.

    Pillow stores those pixel sizes only as the Retina variants of 16 pt and 32 pt
    (ic11, ic12 are written from 32 px and 64 px images), so `iconutil` finds no
    16x16 image. The PNG bytes are the hicolor icons of the same size.
    """
    data = ICNS.read_bytes()
    entries, at = [], 8
    while at < len(data):
        kind = data[at:at + 4]
        size = int.from_bytes(data[at + 4:at + 8], "big")
        if kind not in (b"TOC ", b"icp4", b"icp5"):
            entries.append((kind, data[at + 8:at + size]))
        at += size
    small = [(kind, (HICOLOR / f"{n}x{n}/apps/rustphp.png").read_bytes())
             for kind, n in ((b"icp4", 16), (b"icp5", 32))]
    entries = small + entries
    toc = b"".join(kind + (len(body) + 8).to_bytes(4, "big") for kind, body in entries)
    body = b"TOC " + (len(toc) + 8).to_bytes(4, "big") + toc
    body += b"".join(kind + (len(b) + 8).to_bytes(4, "big") + b for kind, b in entries)
    ICNS.write_bytes(b"icns" + (len(body) + 8).to_bytes(4, "big") + body)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="only verify the icons exist")
    args = parser.parse_args()
    if args.check:
        missing = [p for p in outputs() if not p.is_file()]
        for p in missing:
            print(f"missing: {p.relative_to(ROOT)}", file=sys.stderr)
        return 1 if missing else 0

    logo = master()
    for n in HICOLOR_SIZES:
        save_png(sized(logo, n), HICOLOR / f"{n}x{n}/apps/rustphp.png")
    save_png(sized(logo, 256), UI_ICON)
    # Pillow writes every requested size from the largest image it is given.
    sized(logo, 256).save(ICO, sizes=[(n, n) for n in ICO_SIZES])
    print(f"{ICO.relative_to(ROOT)}: {', '.join(map(str, ICO_SIZES))}")
    ICNS.parent.mkdir(parents=True, exist_ok=True)
    logo.save(ICNS, append_images=[sized(logo, n) for n in ICNS_SIZES[:-1]])
    add_small_icns_entries()
    print(f"{ICNS.relative_to(ROOT)}: {', '.join(map(str, ICNS_SIZES))}")

    spec = importlib.util.spec_from_file_location("msix_assets", MSIX)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.main()


if __name__ == "__main__":
    sys.exit(main())
