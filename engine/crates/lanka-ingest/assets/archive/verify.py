#!/usr/bin/env python3
"""Checks every release asset named in the metadata against GitHub.

For each file in metadata/documents/*.jsonl that carries a release and an
asset, and for the text and manifest assets of months/*.json, the asset must
exist on that release, be fully uploaded, and have exactly the recorded size
and SHA-256 digest (the digest is computed by GitHub). Exits 1 on any mismatch
or missing asset.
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


def expect(tag, name, sha, size, where):
    if not (tag and name and sha and size is not None):
        errors.append(f"{where}: incomplete record ({tag!r}, {name!r})")
        return
    expected.setdefault(tag, {})[name] = (sha.lower(), int(size), where)


for path in sorted(glob.glob("metadata/documents/*.jsonl")):
    with open(path, encoding="utf-8") as f:
        for line in f:
            doc = json.loads(line)
            for file in doc.get("files", []):
                if not file.get("release") and not file.get("asset"):
                    continue
                want = f"https://github.com/{REPO}/releases/download/{file.get('release')}/{file.get('asset')}"
                if file.get("url") != want:
                    errors.append(f"{doc['doc_id']} {file['lang']}: url {file.get('url')} is not {want}")
                expect(file.get("release"), file.get("asset"), file.get("sha256"),
                       file.get("bytes"), f"{doc['doc_id']} {file['lang']}")

for path in sorted(glob.glob("months/*.json")):
    with open(path, encoding="utf-8") as f:
        month = json.load(f)
    for key in ("text", "manifest"):
        a = month.get(key)
        if a:
            expect(a.get("release"), a.get("asset"), a.get("sha256"), a.get("bytes"),
                   f"{month.get('month')} {key}")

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
