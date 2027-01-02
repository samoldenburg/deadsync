#!/usr/bin/env bash
# Build a Showdown test build for Windows and, with --publish, release it on the
# fork so test cabinets can install it from Options > Check for Updates.
#
#   scripts/release-showdown.sh              build and package only
#   scripts/release-showdown.sh --publish    build, package and release
#
# Needs cargo-xwin, python3 and a logged-in gh.
set -euo pipefail
cd "$(dirname "$0")/.."

REPO="${SHOWDOWN_REPO:-samoldenburg/deadsync}"
# Assets of the portable build every test cabinet started from. Each release
# carries everything changed since, so a cabinet can skip releases.
ASSET_BASE=ebfd8b57921a717230263af03eed3a4f1772db0c
TARGET=x86_64-pc-windows-msvc

publish=0
[[ "${1:-}" == "--publish" ]] && publish=1

if [[ -n "$(git status --porcelain --untracked-files=normal -- . ':!tests/fixtures')" ]]; then
    echo "Commit your changes first: a release must match a commit." >&2
    exit 1
fi
commit="$(git rev-parse HEAD)"
if ((publish)); then
    git fetch -q origin
    if [[ -z "$(git branch -r --contains "$commit" --list 'origin/*')" ]]; then
        echo "Push this commit to the fork first." >&2
        exit 1
    fi
fi

base="$(sed -n 's/^version = "\([0-9.]*\)"$/\1/p' Cargo.toml | head -n1)"
last="$(gh release list -R "$REPO" -L 200 --json tagName -q '.[].tagName' |
    sed -n 's/^[0-9.]*-showdown\.\([0-9]*\)$/\1/p' | sort -n | tail -n1)"
version="$base-showdown.$((${last:-0} + 1))"
name="deadsync-v$version-x86_64-windows"
echo "Building $version for $REPO"

DEADSYNC_RELEASE_VERSION="$version" DEADSYNC_UPDATE_REPO="$REPO" \
DEADSYNC_BUILD_HASH="${commit:0:10}" XWIN_ARCH=x86_64 \
    cargo xwin build --target "$TARGET" --profile local --bin deadsync

out=target/showdown-release
mkdir -p "$out"
git diff --name-only --diff-filter=d "$ASSET_BASE" HEAD -- assets |
    python3 -c '
import hashlib, sys, zipfile
exe, archive = sys.argv[1:]
with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    z.write(exe, "DeadSync/deadsync.exe")
    for path in sys.stdin.read().splitlines():
        z.write(path, "DeadSync/" + path)
digest = hashlib.sha256(open(archive, "rb").read()).hexdigest()
open(archive + ".sha256", "w").write(digest + "  " + archive.split("/")[-1] + "\n")
' "target/$TARGET/local/deadsync.exe" "$out/$name.zip"
echo "Packaged $out/$name.zip"

if ((publish)); then
    # No leading v: a v* tag would also start the release workflows.
    gh release create "$version" -R "$REPO" --target "$commit" --latest \
        --title "Showdown test build $version" \
        --notes "Test build for Showdown cabinets. This is an update for an existing install, not a full download: it has the program and changed assets only. For DeadSync itself, use https://github.com/pnn64/deadsync/releases" \
        "$out/$name.zip" "$out/$name.zip.sha256"
fi
