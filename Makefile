# SPDX-License-Identifier: MIT
# ©2026–Present IKI Systems
# Author: Daniel Zhang

# SpeakWith Level Switch — self-contained build. A standalone clone has no parent
# macos/Makefile; every recipe below runs from this directory.

HERE := $(abspath $(dir $(lastword $(MAKEFILE_LIST))))
INSTALL_DIR ?= /Applications
APP_NAME := SpeakWith Level Switch.app
GUI_APP := $(HERE)/src-tauri/target/release/bundle/macos/$(APP_NAME)
DMG_DIR := $(HERE)/src-tauri/target/release/bundle/dmg
INSTALLED_APP := $(INSTALL_DIR)/$(APP_NAME)
BUNDLE_ID := com.ikisystems.speakwith.leveltrigger
# Crate binary name — `pgrep -x` matches this, so a crate rename must update the wait loop.
BIN_NAME := speakwith-level-trigger-gui

# nvm's `node` is a shell function, so a recipe's child shell has none — and Tauri's
# `beforeBuildCommand` spawns a further shell that would not see it either. Resolve
# the real directory here and prepend it. `v2*` keeps ancient v8/v9 installs out, and
# `sort` puts the newest last (Vite 7 needs >= 22.12). Override if node lives elsewhere.
NODE_BIN ?= $(lastword $(sort $(wildcard $(HOME)/.nvm/versions/node/v2*/bin)))
PATH_FOR_BUILD := $(NODE_BIN):$(HOME)/.cargo/bin:/opt/homebrew/bin:$(PATH)

# Sign with a real identity, not ad-hoc: an ad-hoc signature makes every rebuild a new
# TCC client, so the microphone prompt returns on every build. Empty is allowed (Tauri
# falls back to ad-hoc) — it just costs that prompt each time.
SIGN_ID ?= $(shell security find-identity -v -p codesigning 2>/dev/null | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -1)

# The version lives in one place: [package] version in src-tauri/Cargo.toml. Tauri reads it
# from there (tauri.conf.json carries no "version"), and `make release` is the only thing
# that changes it.
APP_VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' "$(HERE)/src-tauri/Cargo.toml" | head -1)

# The build number, YYYYMMDD.n: the date and which build of that day this is. It is merged
# over tauri.conf.json (which always says 1) for the one build, and nothing is written to a
# tracked file. A build system can pass its own: `make build BUILD_NUMBER=42`.
ifeq ($(origin BUILD_NUMBER),undefined)
BUILD_NUMBER := $(shell "$(HERE)/scripts/build-number.sh" next)
endif
TAURI_BUILD_CONFIG := {"bundle":{"macOS":{"bundleVersion":"$(BUILD_NUMBER)"}}}

.PHONY: deps build dmg publish install open run test version changelog release check-build-number

# `npm ci`, not `npm install`, and only when node_modules is absent: ci honours
# package-lock.json exactly, and the Tauri CLI version pinned there has to match
# the `tauri` crate's major.minor or the build is refused.
deps:
	@if [ ! -d "$(HERE)/node_modules" ]; then \
	  echo "deps: npm ci"; \
	  cd "$(HERE)" && PATH="$(PATH_FOR_BUILD)" npm ci; \
	else \
	  echo "deps: node_modules present — skipping"; \
	fi

# CFBundleVersion is one to three dot-separated integers; anything else is refused here
# rather than sealed into a bundle (it also keeps the value safe inside the JSON below).
check-build-number:
	@printf '%s' '$(BUILD_NUMBER)' | grep -Eq '^[0-9]+(\.[0-9]+){0,2}$$' || { \
	  echo "build: BUILD_NUMBER must be one to three dot-separated integers, got '$(BUILD_NUMBER)'" >&2; \
	  exit 2; \
	}

build: check-build-number deps
	@cd "$(HERE)" && \
	  PATH="$(PATH_FOR_BUILD)" APPLE_SIGNING_IDENTITY="$(SIGN_ID)" \
	  cargo tauri build --bundles app --config '$(TAURI_BUILD_CONFIG)'
	@"$(HERE)/scripts/build-number.sh" record "$(BUILD_NUMBER)"
	@echo "build: $(APP_VERSION) ($(BUILD_NUMBER)) $(GUI_APP)"
	@codesign -dvv "$(GUI_APP)" 2>&1 | sed -n 's/^Authority=/build: signed by /p' | head -1

# The download. Same build number and identity as `build`, packaged as a disk image instead of
# a bare .app. Signed but not notarized: `make publish` does that. `built-from` records the
# commit the image came from, which `make publish` compares with the tag; it is overwritten
# before the build starts, so a failed build cannot leave an old answer behind. CI=true skips
# the Finder window styling, which needs a logged-in desktop and permission to control Finder.
dmg: check-build-number deps
	@mkdir -p "$(DMG_DIR)" && echo "an unfinished build" >"$(DMG_DIR)/built-from"
	@cd "$(HERE)" && \
	  if [ -n "$$(git status --porcelain)" ]; then from="uncommitted changes"; \
	  else from=$$(git rev-parse HEAD); fi && \
	  CI=true PATH="$(PATH_FOR_BUILD)" APPLE_SIGNING_IDENTITY="$(SIGN_ID)" \
	  cargo tauri build --bundles dmg --config '$(TAURI_BUILD_CONFIG)' && \
	  echo "$$from" >"$(DMG_DIR)/built-from"
	@"$(HERE)/scripts/build-number.sh" record "$(BUILD_NUMBER)"
	@echo "dmg: $(APP_VERSION) ($(BUILD_NUMBER)) in $(DMG_DIR), from $$(cat "$(DMG_DIR)/built-from")"

# Quit first. `open` on an already-running app activates the existing process
# rather than relaunching it, so a rebuild followed by a bare `open` silently
# shows the previous binary.
#
# `pgrep -x` (exact process NAME), never `pgrep -f`: `-f` matches whole argv, and a
# peer session's argv can carry this path in its prompt text.
install: build
	@osascript -e 'tell application id "$(BUNDLE_ID)" to quit' >/dev/null 2>&1 || true
	@i=0; while pgrep -x $(BIN_NAME) >/dev/null 2>&1 && [ $$i -lt 25 ]; do \
	  sleep 0.2; i=$$((i+1)); \
	done; \
	if pgrep -x $(BIN_NAME) >/dev/null 2>&1; then \
	  echo "install: the running instance did not quit — close it by hand," >&2; \
	  echo "  otherwise the copy in $(INSTALL_DIR) may still be the previous build." >&2; \
	fi
	@echo "install: → $(INSTALLED_APP)"
	@rm -rf "$(INSTALLED_APP)"
	@ditto "$(GUI_APP)" "$(INSTALLED_APP)"
	-@xattr -dr com.apple.quarantine "$(INSTALLED_APP)" 2>/dev/null || true

# `open` on the installed bundle, never Contents/MacOS/…. Running the binary from a
# shell makes the shell the responsible process for TCC, so the microphone prompt
# names the terminal and a grant proves nothing about the app.
open: install
	@open "$(INSTALLED_APP)"

run: open

test:
	@cd "$(HERE)/src-tauri" && PATH="$(PATH_FOR_BUILD)" cargo test

# The build number shown is the one the next build will get.
version:
	@echo "$(APP_VERSION) ($(BUILD_NUMBER))"

# CHANGELOG.md is generated from Conventional-Commit subjects by scripts/changelog.sh —
# never hand-edited. Commits since the last v* tag land under "Unreleased".
changelog:
	@cd "$(HERE)" && scripts/changelog.sh
	@echo "changelog: wrote $(HERE)/CHANGELOG.md"

# `make release VERSION=X.Y.Z` — bumps the version everywhere it is recorded, regenerates
# the changelog, commits and tags vX.Y.Z. It never pushes.
release:
ifneq ($(origin VERSION),command line)
	@echo "release: pass the version on the command line — make release VERSION=X.Y.Z" >&2; exit 2
else
	@cd "$(HERE)" && PATH="$(PATH_FOR_BUILD)" scripts/release.sh "$(VERSION)"
endif

# `make publish VERSION=X.Y.Z` — notarizes and staples the image `make dmg` built, then
# creates the GitHub Release for the already-pushed tag vX.Y.Z. It never pushes, never
# builds and never installs. `CHECK=1` stops after the checks, before anything is sent.
publish:
ifneq ($(origin VERSION),command line)
	@echo "publish: pass the version on the command line — make publish VERSION=X.Y.Z" >&2; exit 2
else
	@cd "$(HERE)" && PATH="$(PATH_FOR_BUILD)" scripts/publish.sh $(if $(CHECK),--check) "$(VERSION)"
endif
