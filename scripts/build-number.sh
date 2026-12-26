#!/bin/sh
# SPDX-License-Identifier: MIT
# ©2026–Present IKI Systems
# Author: Daniel Zhang
#
# build-number.sh next        print the number the next build gets
# build-number.sh record N    remember N as the last one used
#
# A build number is YYYYMMDD.n: the date of the build, and which build of that day it was.
# The last one used is kept in .build_number, which is not tracked: a build must not change
# the tree it was built from. Losing the file restarts n for that day only. The Makefile
# records a number once its build succeeds, so a failed build does not use one up.

set -eu

FILE=$(cd "$(dirname "$0")/.." && pwd)/.build_number

valid() {
  printf '%s' "$1" | grep -Eq '^[0-9]{8}\.[1-9][0-9]*$'
}

case "${1:-}" in
  next)
    today=$(date +%Y%m%d)
    last=$(cat "$FILE" 2>/dev/null || true)
    # -ge, not -eq: if the clock went backwards, keep counting on the later date so that
    # numbers never go down.
    if valid "$last" && [ "${last%.*}" -ge "$today" ]; then
      echo "${last%.*}.$((${last#*.} + 1))"
    else
      echo "$today.1"
    fi
    ;;
  record)
    # A number supplied in some other form belongs to whoever supplied it.
    if valid "${2:-}"; then echo "$2" >"$FILE"; fi
    ;;
  *)
    echo "usage: scripts/build-number.sh next | record N" >&2
    exit 2
    ;;
esac
