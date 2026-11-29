# CaramOS — Unified Pure-Rust Workspace Makefile (Debian 13 Trixie + Calamares + GTK4/libadwaita)
CARGO ?= cargo
VERSION ?= 0.1.0

CTL_BIN := target/release/caramos-ctl
UI_BIN := target/release/caramos-ui
APP_CENTER_BIN := target/release/caramos-app-center
DRIVER_CHECK_BIN := target/release/caramos-driver-check
UPDATE_CENTER_BIN := target/release/caramos-update-center
HELP_BIN := target/release/caramos-help

STAGE_BINS := \
	--stage-bin $(CTL_BIN) \
	--stage-bin $(UI_BIN) \
	--stage-bin $(APP_CENTER_BIN) \
	--stage-bin $(DRIVER_CHECK_BIN) \
	--stage-bin $(UPDATE_CENTER_BIN) \
	--stage-bin $(HELP_BIN)

WORK_DIR ?= ./build
UI_OVERLAY_DIR := $(WORK_DIR)/ui_overlay
WALLPAPER_DIR ?= ./config/includes.chroot/usr/share/backgrounds
ASSETS_DIR ?= ./assets
INCLUDES_DIR ?= ./config/includes.chroot
PACKAGES_FILE ?= ./config/packages.txt
ISO_OUT ?= $(WORK_DIR)/CaramOS-$(VERSION)-debian-trixie-amd64.iso

CAPT_DEB := $(firstword $(wildcard packages/printer-driver-captdriver/build/printer-driver-captdriver_*_amd64.deb))
EXTRA_DEB_FLAGS := $(if $(CAPT_DEB),--extra-deb $(CAPT_DEB),)

.PHONY: all fmt check test build-bin captdriver stage-ui prune dry-run build release clean distclean

all: check test build-bin

fmt:
	$(CARGO) fmt --all

check:
	$(CARGO) clippy --workspace --all-targets -- -D warnings -D clippy::unwrap_used -D clippy::expect_used -D clippy::panic

test:
	$(CARGO) test --workspace

build-bin:
	$(CARGO) build --workspace --release

captdriver:
	$(MAKE) -C packages/printer-driver-captdriver deb-local

stage-ui: build-bin
	$(UI_BIN) branding \
		--output-root $(UI_OVERLAY_DIR) \
		--wallpaper-dir $(WALLPAPER_DIR) \
		--assets-dir $(ASSETS_DIR) \
		--version-str $(VERSION)

prune: build-bin
	$(CTL_BIN) prune --repo-root . --execute

dry-run: stage-ui
	$(CTL_BIN) build \
		--dry-run \
		--version-str $(VERSION) \
		--work-dir $(WORK_DIR)_dryrun \
		--includes-dir $(INCLUDES_DIR) \
		--packages-file $(PACKAGES_FILE) \
		--extra-overlay $(UI_OVERLAY_DIR) \
		--output-iso $(WORK_DIR)_dryrun/CaramOS-$(VERSION)-debian-trixie-amd64.iso \
		$(STAGE_BINS) \
		$(EXTRA_DEB_FLAGS)

build: stage-ui
	sudo env "GITHUB_TOKEN=$${GITHUB_TOKEN:-}" $(CTL_BIN) build \
		--version-str $(VERSION) \
		--work-dir $(WORK_DIR) \
		--includes-dir $(INCLUDES_DIR) \
		--packages-file $(PACKAGES_FILE) \
		--extra-overlay $(UI_OVERLAY_DIR) \
		--output-iso $(ISO_OUT) \
		$(STAGE_BINS) \
		$(EXTRA_DEB_FLAGS)

release: stage-ui
	sudo env "GITHUB_TOKEN=$${GITHUB_TOKEN:-}" $(CTL_BIN) build \
		--release \
		--version-str $(VERSION) \
		--work-dir $(WORK_DIR) \
		--includes-dir $(INCLUDES_DIR) \
		--packages-file $(PACKAGES_FILE) \
		--extra-overlay $(UI_OVERLAY_DIR) \
		--output-iso $(ISO_OUT) \
		$(STAGE_BINS) \
		$(EXTRA_DEB_FLAGS)

clean:
	rm -rf $(WORK_DIR) $(WORK_DIR)_dryrun

distclean: clean
	$(CARGO) clean
