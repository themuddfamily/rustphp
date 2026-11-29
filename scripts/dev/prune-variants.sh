#!/usr/bin/env bash
# Removes superseded build variants from a Cargo target directory.
#
#   scripts/dev/prune-variants.sh [--delete] [--keep-hours N] [TARGET_DIR]
#
# Cargo gives every unit (crate x target x profile x features x flags x the
# hashes of its dependencies) its own artifact name and never deletes old
# ones. A dependency bump, a changed feature set or a `-p` run that unifies
# features differently therefore leaves a complete second copy of everything
# above it in deps/ (docs/build-footprint.md, "Round 2"). cargo-sweep's
# --time only sees age, so a target used daily keeps every variant.
#
# This groups the units in .fingerprint/ by everything except their
# dependency hashes (package, unit, features, profile, flags, target) and,
# per group, keeps the most recently used variant plus any used within the
# last N hours (default 24); the others are superseded. "Used" is the newest
# of the unit's build time and the access times of its fingerprint hash and
# dep-info files, which Cargo reads on every freshness check (relatime
# updates them at least daily). A pruned variant that is needed again is
# simply rebuilt.
#
# Without --delete it only reports. With it, profiles whose Cargo lock is held
# by a running build are skipped (and builds wait while it deletes). CARGO_TARGET_DIR is honoured.
set -euo pipefail
delete=0 keep_hours=24 target=""
while [ $# -gt 0 ]; do
    case "$1" in
        --delete) delete=1 ;;
        --keep-hours) keep_hours="$2"; shift ;;
        -h|--help) sed -n '2,24p' "$0"; exit 0 ;;
        *) target="$1" ;;
    esac
    shift
done
target="${target:-${CARGO_TARGET_DIR:-target}}"
[ -d "$target" ] || { echo "no target directory: $target" >&2; exit 2; }
exec python3 - "$target" "$delete" "$keep_hours" <<'EOF'
import fcntl, json, os, re, shutil, sys, time
from collections import defaultdict

target, delete, keep_hours = sys.argv[1], sys.argv[2] == "1", float(sys.argv[3])
HASHED = re.compile(r"^(?P<name>.+)-(?P<hash>[0-9a-f]{16})$")
now = time.time()

def profiles(root):
    """Directories with a .fingerprint/: target/<profile> and target/<triple>/<profile>."""
    for d in sorted(os.listdir(root)):
        p = os.path.join(root, d)
        if not os.path.isdir(p) or d in ("tmp", "doc", "package"):
            continue
        if os.path.isdir(os.path.join(p, ".fingerprint")):
            yield p
        else:
            for s in sorted(os.listdir(p)):
                q = os.path.join(p, s)
                if os.path.isdir(os.path.join(q, ".fingerprint")):
                    yield q

def size(path):
    if os.path.isdir(path) and not os.path.islink(path):
        return sum(os.lstat(os.path.join(dp, f)).st_blocks * 512
                   for dp, _, fs in os.walk(path) for f in fs)
    try:
        return os.lstat(path).st_blocks * 512
    except OSError:
        return 0

def last_used(unit_dir, json_name):
    t = 0.0
    stem = json_name[:-5]
    for f, use_atime in ((json_name, False), (stem, True), ("dep-" + stem, True)):
        try:
            st = os.stat(os.path.join(unit_dir, f))
        except OSError:
            continue
        t = max(t, st.st_mtime, st.st_atime if use_atime else 0)
    return t

def locked(pdir):
    """True when a Cargo process holds one of the profile's locks."""
    handles = []
    try:
        for name in (".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"):
            path = os.path.join(pdir, name)
            if not os.path.exists(path):
                continue
            fh = open(path, "r")
            handles.append(fh)
            try:
                fcntl.flock(fh, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except OSError:
                return True, []
        return False, handles
    except OSError:
        return True, []

grand_files = grand_bytes = 0
for pdir in profiles(target):
    busy, held = locked(pdir) if delete else (False, [])
    if busy:
        print(f"{pdir}: skipped, a cargo build holds its lock")
        continue
    fp_root = os.path.join(pdir, ".fingerprint")
    groups = defaultdict(list)
    unit_count = 0
    for d in os.listdir(fp_root):
        m = HASHED.match(d)
        if not m:
            continue
        unit_dir = os.path.join(fp_root, d)
        for f in os.listdir(unit_dir):
            if not f.endswith(".json"):
                continue
            try:
                j = json.load(open(os.path.join(unit_dir, f)))
            except (OSError, ValueError):
                continue
            unit_count += 1
            key = (m["name"], f, j.get("features"), j.get("profile"), j.get("target"),
                   json.dumps(j.get("rustflags")), j.get("config"), json.dumps(j.get("compile_kind")))
            groups[key].append((last_used(unit_dir, f), m["hash"]))
    stale = set()
    for variants in groups.values():
        variants.sort(reverse=True)
        for used, h in variants[1:]:
            if now - used > keep_hours * 3600:
                stale.add(h)
    # A fingerprint dir can hold several units; prune it only if all of them are stale.
    live = {h for vs in groups.values() for _, h in vs} - stale
    stale -= live
    paths = []
    if stale:
        pat = re.compile(r"-(%s)(\.|$)" % "|".join(sorted(stale)))
        for sub in (".fingerprint", "build", "deps", "examples", "incremental"):
            sdir = os.path.join(pdir, sub)
            if os.path.isdir(sdir):
                paths += [os.path.join(sdir, f) for f in os.listdir(sdir) if pat.search(f)]
    nbytes = sum(size(p) for p in paths)
    grand_files += len(paths)
    grand_bytes += nbytes
    verb = "removed" if delete else "would remove"
    print(f"{pdir}: {unit_count} units, {len(stale)} superseded variants: {verb} "
          f"{len(paths)} entries, {nbytes / 1e9:.2f} GB")
    if delete:
        for p in paths:
            if os.path.isdir(p) and not os.path.islink(p):
                shutil.rmtree(p, ignore_errors=True)
            else:
                try:
                    os.unlink(p)
                except OSError:
                    pass
    for fh in held:
        fh.close()
print(f"total: {grand_files} entries, {grand_bytes / 1e9:.2f} GB" + ("" if delete else " (dry run; --delete removes them)"))
EOF
