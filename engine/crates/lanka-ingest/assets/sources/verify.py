#!/usr/bin/env python3
"""Checks every release asset named in the metadata against GitHub.

For each line of metadata/*.jsonl (one mirrored source file) the asset must
exist on its release, be fully uploaded, and have exactly the recorded size and
SHA-256 digest (the digest is computed by GitHub). The recorded url must be the
stable release-asset URL. Exits 1 on any mismatch or missing asset.
"""
import glob
import json
import os
import subprocess
import sys

REPO = os.environ["GITHUB_REPOSITORY"]
errors = []


def gh_pages(path):
    out = subprocess.run(
        ["gh", "api", "--paginate", "--slurp", path],
        check=True, capture_output=True, text=True,
    ).stdout
    pages = json.loads(out)
    return [x for page in pages for x in (page if isinstance(page, list) else [page])]


# release tag -> asset name -> (sha256, bytes, where)
expected = {}

for path in sorted(glob.glob("metadata/*.jsonl")):
    with open(path, encoding="utf-8") as f:
        for n, line in enumerate(f, 1):
            rec = json.loads(line)
            where = f"{path}:{n}"
            tag, name = rec.get("release"), rec.get("asset")
            if not (tag and name and rec.get("sha256") and rec.get("bytes") is not None):
                errors.append(f"{where}: incomplete record ({tag!r}, {name!r})")
                continue
            want = f"https://github.com/{REPO}/releases/download/{tag}/{name}"
            if rec.get("url") != want:
                errors.append(f"{where}: url {rec.get('url')} is not {want}")
            expected.setdefault(tag, {})[name] = (rec["sha256"].lower(), int(rec["bytes"]), where)

releases = {r["tag_name"]: r for r in gh_pages(f"repos/{REPO}/releases?per_page=100")}
checked = 0
for tag, assets in sorted(expected.items()):
    rel = releases.get(tag)
    if rel is None:
        errors.append(f"release {tag} is missing ({len(assets)} assets expected)")
        continue
    have = {a["name"]: a for a in rel.get("assets", [])}
    if any(n not in have for n in assets):
        # the release listing may be truncated: ask for every page of its assets
        have = {a["name"]: a for a in gh_pages(f"repos/{REPO}/releases/{rel['id']}/assets?per_page=100")}
    for name, (sha, size, where) in assets.items():
        a = have.get(name)
        checked += 1
        if a is None:
            errors.append(f"{tag}/{name}: missing ({where})")
        elif a.get("state") != "uploaded":
            errors.append(f"{tag}/{name}: state is {a.get('state')} ({where})")
        elif a["size"] != size:
            errors.append(f"{tag}/{name}: {a['size']} bytes on GitHub, {size} in the metadata ({where})")
        elif (a.get("digest") or "").lower() != f"sha256:{sha}":
            errors.append(f"{tag}/{name}: digest {a.get('digest')} on GitHub, sha256:{sha} in the metadata ({where})")

print(f"checked {checked} assets in {len(expected)} releases; {len(errors)} problems")
for e in errors[:200]:
    print(f"::error::{e}")
if len(errors) > 200:
    print(f"... and {len(errors) - 200} more")
sys.exit(1 if errors else 0)
