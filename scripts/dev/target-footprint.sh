#!/usr/bin/env bash
# Reports where a Cargo target directory's disk space goes, by category and,
# for test/example executables, by crate and feature configuration (php-only
# vs. python, read from Cargo's fingerprint records), then the superseded build
# variants that scripts/dev/prune-variants.sh would remove. Read-only.
#
#   scripts/dev/target-footprint.sh [TARGET_DIR]        (default: $CARGO_TARGET_DIR or ./target)
#   TOP=20 scripts/dev/target-footprint.sh               (rows in the per-crate table)
set -euo pipefail
target="${1:-${CARGO_TARGET_DIR:-target}}"
[ -d "$target" ] || { echo "no target directory: $target" >&2; exit 2; }
python3 - "$target" "${TOP:-15}" <<'EOF'
import json, os, re, stat, sys
from collections import defaultdict

target, top = sys.argv[1], int(sys.argv[2])
GB = 1e9

def size(path):
    try:
        return os.lstat(path).st_blocks * 512
    except OSError:
        return 0

def walk_size(root):
    total = 0
    for dirpath, _, files in os.walk(root):
        for f in files:
            total += size(os.path.join(dirpath, f))
    return total

def features_of(fingerprint_dir):
    """'python' / 'php-only' / '?' from a unit's fingerprint JSON."""
    try:
        for f in os.listdir(fingerprint_dir):
            if f.endswith(".json"):
                feats = json.loads(json.load(open(os.path.join(fingerprint_dir, f)))["features"])
                return "python" if "python" in feats else "php-only"
    except (OSError, ValueError, KeyError):
        pass
    return "?"

HASHED = re.compile(r"^(?P<name>.+)-(?P<hash>[0-9a-f]{16})$")
total_all = walk_size(target)
print(f"{target}: {total_all / GB:.1f} GB")
for profile in sorted(os.listdir(target)):
    pdir = os.path.join(target, profile)
    if not os.path.isdir(pdir) or profile in ("tmp", "doc", "package") or not os.path.isdir(os.path.join(pdir, "deps")):
        continue
    fp_root = os.path.join(pdir, ".fingerprint")
    by_hash = {}
    if os.path.isdir(fp_root):
        for d in os.listdir(fp_root):
            m = HASHED.match(d)
            if m:
                by_hash[m["hash"]] = os.path.join(fp_root, d)
    cats = defaultdict(int)
    per_crate = defaultdict(lambda: defaultdict(int))
    copies = defaultdict(int)
    for sub in ("deps", "examples"):
        d = os.path.join(pdir, sub)
        if not os.path.isdir(d):
            continue
        for f in os.listdir(d):
            p = os.path.join(d, f)
            s = size(p)
            try:
                st = os.lstat(p)
            except OSError:
                continue
            if f.endswith((".rlib",)):
                cats["rlib"] += s
            elif f.endswith(".rmeta"):
                cats["rmeta"] += s
            elif f.endswith((".so", ".dylib", ".dll")):
                cats["dylib / proc-macro"] += s
            elif f.endswith(".d"):
                cats["dep-info (.d)"] += s
            elif f.endswith((".o", ".dwo", ".dwp")):
                cats["objects / split debuginfo (.o .dwo)"] += s
            elif stat.S_ISREG(st.st_mode) and st.st_mode & 0o111:
                kind = "example executables" if sub == "examples" else "test executables"
                cats[kind] += s
                m = HASHED.match(f)
                if m:
                    conf = features_of(by_hash[m["hash"]]) if m["hash"] in by_hash else "?"
                    per_crate[(sub, m["name"])][conf] += s
                    copies[(sub, m["name"])] += 1
            else:
                cats[f"other in {sub}/"] += s
    for sub in ("build", "incremental", ".fingerprint"):
        d = os.path.join(pdir, sub)
        if os.path.isdir(d):
            cats[sub + "/"] += walk_size(d)
    top_files = sum(size(os.path.join(pdir, f)) for f in os.listdir(pdir) if os.path.isfile(os.path.join(pdir, f)))
    cats["top-level binaries"] += top_files
    ptotal = sum(cats.values())
    print(f"\n== {profile}: {ptotal / GB:.1f} GB")
    for k, v in sorted(cats.items(), key=lambda kv: -kv[1]):
        if v:
            print(f"  {k:<40} {v / GB:7.2f} GB")
    conf_tot = defaultdict(int)
    for (_, _), confs in per_crate.items():
        for c, v in confs.items():
            conf_tot[c] += v
    if conf_tot:
        print("  executables by feature configuration: " + ", ".join(f"{c} {v / GB:.1f} GB" for c, v in sorted(conf_tot.items())))
        rows = sorted(per_crate.items(), key=lambda kv: -sum(kv[1].values()))[:top]
        print(f"  largest executable groups (copies = builds kept for any config/profile/worktree):")
        for (sub, name), confs in rows:
            detail = ", ".join(f"{c} {v / GB:.2f}" for c, v in sorted(confs.items()))
            print(f"    {sub + '/' + name:<52} {sum(confs.values()) / GB:6.2f} GB  x{copies[(sub, name)]:<3} ({detail})")
EOF
echo
echo "superseded variants (scripts/dev/prune-variants.sh --delete removes them):"
"$(dirname "$0")/prune-variants.sh" "$target" | sed 's/^/  /'
