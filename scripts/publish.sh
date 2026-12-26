#!/bin/sh
# SPDX-License-Identifier: MIT
# ©2026–Present IKI Systems
# Author: Daniel Zhang
#
# publish.sh [--check] VERSION — put the disk image for vVERSION on GitHub Releases.
#
# Takes the image `make dmg` built, has Apple notarize it, staples the ticket, confirms
# Gatekeeper accepts it, then creates the GitHub Release for the tag with that version's
# CHANGELOG.md section as its notes. Run it through `make publish VERSION=X.Y.Z`.
#
# Every check comes before anything is sent. --check stops there.
#
# It never pushes: the tag must already be on GitHub. It never builds and never installs.
# After a failure it is safe to run again — an image Apple has already
# notarized is not submitted a second time.
#
#   NOTARY_PROFILE   notarytool keychain profile (default: speakwith-notary)

set -eu

OWNER=d108
REPO=$OWNER/SpeakWith-Level-Switch
NAME="SpeakWith Level Switch"
NOTARY_PROFILE=${NOTARY_PROFILE:-speakwith-notary}

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"
BUNDLE=src-tauri/target/release/bundle
WORK=$BUNDLE/publish # untracked build output, overwritten by every run

die() {
  echo "publish: $*" >&2
  exit 1
}

CHECK_ONLY=0
if [ "${1:-}" = --check ]; then
  CHECK_ONLY=1
  shift
fi
[ $# -eq 1 ] || die "usage: scripts/publish.sh [--check] X.Y.Z"
VERSION=$1
TAG="v$VERSION"

printf '%s' "$VERSION" | grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' ||
  die "'$VERSION' is not X.Y.Z"

for tool in git gh xcrun codesign spctl hdiutil plutil lipo; do
  command -v "$tool" >/dev/null 2>&1 || die "$tool not found on PATH"
done

# 1. The source: a clean tree sitting exactly on the tag.
[ "$(git rev-parse --show-toplevel)" = "$ROOT" ] ||
  die "$ROOT is not the top of its own git repository"
[ -z "$(git status --porcelain)" ] || die "the working tree is not clean"
tag_object=$(git rev-parse -q --verify "refs/tags/$TAG") || die "there is no local tag $TAG"
tag_commit=$(git rev-parse "$TAG^{commit}")
[ "$(git rev-parse HEAD)" = "$tag_commit" ] ||
  die "HEAD is not $TAG — check out the tag, then run make dmg again"

# 2. The notes: that version's changelog section, without its heading.
mkdir -p "$WORK"
NOTES=$WORK/notes.md
awk -v heading="## [$VERSION] - " '
  index($0, heading) == 1 { found = 1; next }
  found && /^## / { exit }
  found && (started || NF) { started = 1; print }
' CHANGELOG.md >"$NOTES"
[ -s "$NOTES" ] || die "CHANGELOG.md has no section for $VERSION"

# 3. The image: built from the tagged commit, holding this version, signed.
set -- "$BUNDLE/dmg/${NAME}_${VERSION}_"*.dmg
[ -f "$1" ] || die "no $VERSION disk image in $BUNDLE/dmg — run make dmg"
[ $# -eq 1 ] || die "more than one $VERSION disk image in $BUNDLE/dmg"
DMG=$1
built_from=$(cat "$BUNDLE/dmg/built-from" 2>/dev/null) || built_from="an unknown commit"
[ "$built_from" = "$tag_commit" ] ||
  die "the disk image is from $built_from, not $TAG — run make dmg"

# Mounted in the system temp directory: macOS refuses a mount point inside an external
# volume, which is where this checkout may live.
MNT=$(mktemp -d)
mounted=0
eject() {
  if [ "$mounted" -eq 1 ]; then
    hdiutil detach "$MNT" >/dev/null 2>&1 || echo "publish: could not eject $MNT" >&2
    mounted=0
  fi
  rmdir "$MNT" 2>/dev/null || true
}
trap eject EXIT
trap 'exit 130' INT TERM
hdiutil attach -nobrowse -readonly -mountpoint "$MNT" "$DMG" >"$WORK/attach.log" 2>&1 ||
  die "could not open $DMG: $(tail -1 "$WORK/attach.log")"
mounted=1
APP="$MNT/$NAME.app"
app_version=$(plutil -extract CFBundleShortVersionString raw -o - "$APP/Contents/Info.plist")
[ "$app_version" = "$VERSION" ] || die "the app inside is $app_version, not $VERSION"
app_build=$(plutil -extract CFBundleVersion raw -o - "$APP/Contents/Info.plist")
for signed in "$APP" "$DMG"; do
  codesign --verify --strict "$signed" 2>/dev/null || die "bad signature: $signed"
  codesign -dvv "$signed" 2>&1 | grep -q '^Authority=Developer ID Application: ' ||
    die "not signed with a Developer ID: $signed"
done
arch=$(lipo -archs "$APP/Contents/MacOS/"* | tr ' ' '-')
eject

# 4. GitHub: the right account, the same tag, no release yet. The token is used for this
#    script only, so whichever account gh has active stays active.
GH_TOKEN=$(gh auth token --hostname github.com --user "$OWNER" 2>/dev/null) ||
  die "gh is not logged in as $OWNER — run: gh auth login"
export GH_TOKEN
login=$(gh api user --jq .login) || die "GitHub did not accept the $OWNER login"
[ "$login" = "$OWNER" ] || die "gh answered as $login, not $OWNER"
remote_tag=$(gh api "repos/$REPO/git/ref/tags/$TAG" --jq .object.sha 2>/dev/null) ||
  die "could not find $TAG on GitHub — push it first"
[ "$remote_tag" = "$tag_object" ] ||
  die "$TAG on GitHub is not the local $TAG — push the tag again"
releases=$(gh release list --repo "$REPO" --limit 200 --json tagName --jq '.[].tagName') ||
  die "could not list the releases on GitHub"
if printf '%s\n' "$releases" | grep -Fxq "$TAG"; then
  die "$TAG already has a release on GitHub"
fi

# 5. Notarization: already stapled, or credentials to get there.
stapled=0
if xcrun stapler validate "$DMG" >/dev/null 2>&1; then
  stapled=1
else
  xcrun notarytool history --keychain-profile "$NOTARY_PROFILE" >/dev/null 2>&1 ||
    die "notarytool cannot use the keychain profile '$NOTARY_PROFILE' — run: xcrun notarytool store-credentials $NOTARY_PROFILE"
fi

echo "publish: $TAG checks passed — build $app_build, $arch, $DMG"
if [ "$CHECK_ONLY" -eq 1 ]; then
  echo "publish: only checking, so nothing was sent"
  exit 0
fi

# 6. Notarize and staple. The status is read back rather than trusted from an exit code.
#    Stapling is tried first: if an earlier run was interrupted while waiting, Apple may
#    have finished since, and the ticket is there without submitting again.
if [ "$stapled" -eq 0 ] && xcrun stapler staple "$DMG" >/dev/null 2>&1; then
  stapled=1
fi
if [ "$stapled" -eq 0 ]; then
  xcrun notarytool submit "$DMG" --keychain-profile "$NOTARY_PROFILE" \
    --output-format json >"$WORK/submit.json" || die "the notary submission failed"
  id=$(plutil -extract id raw -o - "$WORK/submit.json")
  echo "publish: submitted to Apple as $id — waiting (a first submission can take hours)"
  xcrun notarytool wait "$id" --keychain-profile "$NOTARY_PROFILE" || true
  xcrun notarytool info "$id" --keychain-profile "$NOTARY_PROFILE" \
    --output-format json >"$WORK/info.json" || die "could not read the status of $id"
  status=$(plutil -extract status raw -o - "$WORK/info.json")
  [ "$status" = Accepted ] ||
    die "notarization is '$status' — see: xcrun notarytool log $id --keychain-profile $NOTARY_PROFILE"
  xcrun stapler staple "$DMG" >/dev/null || die "could not staple the ticket"
fi
xcrun stapler validate "$DMG" >/dev/null || die "the stapled ticket does not validate"

# Without the context, spctl answers "Insufficient Context" for any disk image.
verdict=$(spctl --assess --type open --context context:primary-signature --verbose=4 "$DMG" 2>&1) || true
case $verdict in
  *": accepted"*"source=Notarized Developer ID"*) ;;
  *) die "Gatekeeper does not accept the image: $verdict" ;;
esac
echo "publish: notarized, stapled, accepted by Gatekeeper"

# 7. The release. --verify-tag, or gh would invent a missing tag from the default branch.
#    GitHub rewrites spaces in asset names, so the upload gets a name without any.
ASSET="$WORK/SpeakWith-Level-Switch-$VERSION-$arch.dmg"
cp "$DMG" "$ASSET"
gh release create "$TAG" --repo "$REPO" --verify-tag \
  --title "$NAME $VERSION" --notes-file "$NOTES" "$ASSET"
gh release view "$TAG" --repo "$REPO" --json url,assets \
  --jq '"publish: \(.url)", (.assets[] | "publish: \(.name) (\(.size) bytes)")'
