#!/bin/sh
# SPDX-License-Identifier: MIT
# ©2026–Present IKI Systems
# Author: Daniel Zhang
#
# release.sh VERSION — the only thing that changes this app's version.
#
# Writes VERSION everywhere it is recorded (src-tauri/Cargo.toml is the source of truth;
# Cargo.lock, package.json and package-lock.json follow), regenerates CHANGELOG.md, then
# commits exactly those files as `chore(release): vVERSION` and tags `vVERSION`.
# It never pushes. Run it through `make release VERSION=X.Y.Z`, which supplies the PATH.
#
# The build number is not touched here: `make build` and `make dmg` work it out themselves.

set -eu

CRATE=speakwith-level-trigger-gui
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

die() {
  echo "release: $*" >&2
  exit 1
}

[ $# -eq 1 ] || die "usage: scripts/release.sh X.Y.Z"
VERSION=$1
TAG="v$VERSION"

printf '%s' "$VERSION" | grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' ||
  die "'$VERSION' is not X.Y.Z"

for tool in git cargo npm; do
  command -v "$tool" >/dev/null 2>&1 || die "$tool not found on PATH"
done

[ "$(git rev-parse --show-toplevel)" = "$ROOT" ] ||
  die "$ROOT is not the top of its own git repository"
[ -z "$(git status --porcelain)" ] ||
  die "the working tree is not clean — commit or set aside your changes first"
if git rev-parse -q --verify "refs/tags/$TAG" >/dev/null; then
  die "tag $TAG already exists"
fi

FILES="src-tauri/Cargo.toml src-tauri/Cargo.lock package.json package-lock.json CHANGELOG.md"

# Until the commit exists, any failure puts the tree back exactly as it was (it was clean).
committed=0
restore() {
  if [ "$committed" -eq 0 ]; then
    # shellcheck disable=SC2086
    git checkout -- $FILES 2>/dev/null || true
    echo "release: failed — no commit, no tag; files restored" >&2
  fi
}
trap restore EXIT

# 1. Cargo.toml — the version line inside [package], and only that one.
awk -v v="$VERSION" '
  /^\[/ { in_pkg = ($0 == "[package]") }
  in_pkg && !done && /^version = "/ { print "version = \"" v "\""; done = 1; next }
  { print }
  END { if (!done) exit 1 }
' src-tauri/Cargo.toml >src-tauri/Cargo.toml.release-tmp ||
  { rm -f src-tauri/Cargo.toml.release-tmp; die "no [package] version line in src-tauri/Cargo.toml"; }
mv src-tauri/Cargo.toml.release-tmp src-tauri/Cargo.toml

# 2. Cargo.lock carries the crate's own version; --offline keeps every dependency put.
(cd src-tauri && cargo update --offline --package "$CRATE" >/dev/null 2>&1) ||
  die "cargo could not refresh src-tauri/Cargo.lock"

# 3. package.json + package-lock.json (cosmetic — the package is private — but kept in step).
npm version "$VERSION" --no-git-tag-version --allow-same-version >/dev/null

# 4. Changelog: everything since the previous tag becomes the section for this one.
scripts/changelog.sh --tag "$TAG"

# 5. Commit exactly those paths, then tag.
# shellcheck disable=SC2086
git commit -q -m "chore(release): $TAG" -- $FILES
committed=1
# The tag carries its commit's date, so the two never disagree.
GIT_COMMITTER_DATE=$(git log -1 --date=raw --format=%cd) \
  git tag -a "$TAG" -m "SpeakWith Level Switch $VERSION"

echo "release: $TAG committed and tagged — $(git rev-parse --short HEAD)"
echo "release: nothing was pushed. When you are ready:"
echo "  git push <remote> $(git symbolic-ref --short HEAD) && git push <remote> $TAG"
echo "release: then, to put the download on GitHub:"
echo "  make dmg && make publish VERSION=$VERSION"
