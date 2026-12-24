#!/bin/sh
# SPDX-License-Identifier: MIT
# ©2026–Present IKI Systems
# Author: Daniel Zhang
#
# changelog.sh [--tag vX.Y.Z] — regenerate CHANGELOG.md from Conventional-Commit subjects.
#
# Each `v*` tag reachable from HEAD becomes a section; commits after the newest tag go
# under "Unreleased" — or, with --tag, under that version dated today (release.sh uses
# this just before it creates the tag).
#
#   feat → Added · perf, refactor → Changed · fix → Fixed · docs → Documentation
#   chore, ci, build, test, style and non-conventional subjects are left out.
#
# Plain git and awk on purpose: this repository uses SHA-256 object names, which the
# libgit2-based changelog tools (git-cliff among them) cannot open.

set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

NEW_TAG=
case "${1:-}" in
  "") ;;
  --tag)
    [ $# -eq 2 ] || { echo "changelog: --tag needs a value" >&2; exit 2; }
    NEW_TAG=$2
    ;;
  *)
    echo "usage: scripts/changelog.sh [--tag vX.Y.Z]" >&2
    exit 2
    ;;
esac

# section RANGE — print the grouped entries for one commit range (nothing if none qualify).
section() {
  git log --reverse --format=%s "$1" | awk '
    BEGIN {
      n = split("Added Changed Fixed Documentation", order, " ")
      group["feat"] = "Added"; group["perf"] = "Changed"; group["refactor"] = "Changed"
      group["fix"] = "Fixed"; group["docs"] = "Documentation"
    }
    {
      colon = index($0, ": ")
      if (colon == 0) next
      head = substr($0, 1, colon - 1); text = substr($0, colon + 2)
      sub(/!$/, "", head)
      scope = ""
      paren = index(head, "(")
      if (paren > 0 && substr(head, length(head)) == ")") {
        scope = substr(head, paren + 1, length(head) - paren - 1)
        head = substr(head, 1, paren - 1)
      }
      if (!(head in group) || text == "") next
      text = toupper(substr(text, 1, 1)) substr(text, 2)
      line = "- " (scope != "" ? "**" scope ":** " : "") text
      g = group[head]
      body[g] = body[g] line "\n"
    }
    END {
      for (i = 1; i <= n; i++) if (order[i] in body) printf "\n### %s\n\n%s", order[i], body[order[i]]
    }'
}

# release HEADING RANGE — a section is always printed for a real version, even an empty one.
release() {
  printf '\n## %s\n' "$1"
  entries=$(section "$2")
  if [ -n "$entries" ]; then
    printf '%s\n' "$entries"
  else
    printf '\n- No user-facing changes.\n'
  fi
}

generate() {
  cat <<'EOF'
# Changelog

All notable changes to SpeakWith Level Switch are recorded here.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the
project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html). This file is
generated from commit subjects by `make changelog` — do not edit it by hand.
EOF

  tags=$(git tag --list 'v[0-9]*' --merged HEAD --sort=-v:refname)
  newest=$(printf '%s\n' "$tags" | head -1)
  if [ -n "$newest" ]; then pending="$newest..HEAD"; else pending=HEAD; fi

  if [ -n "$NEW_TAG" ]; then
    release "[${NEW_TAG#v}] - $(date +%Y-%m-%d)" "$pending"
  else
    entries=$(section "$pending")
    if [ -n "$entries" ]; then
      printf '\n## [Unreleased]\n%s\n' "$entries"
    fi
  fi

  # Newest first; each tag covers the commits back to the tag before it.
  set -- $tags
  while [ $# -gt 0 ]; do
    if [ $# -gt 1 ]; then range="$2..$1"; else range=$1; fi
    release "[${1#v}] - $(git log -1 --format=%cs "$1")" "$range"
    shift
  done
}

generate >CHANGELOG.md.tmp
mv CHANGELOG.md.tmp CHANGELOG.md
