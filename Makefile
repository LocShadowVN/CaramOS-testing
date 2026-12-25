# CaramOS — Unified Pure-Rust Workspace Makefile (Debian 13 Trixie — Desktop GNOME / Education XFCE / Server)
CARGO ?= cargo
VERSION ?= 0.1.2-testing.5
EDITION ?= desktop
BOOTLOADER ?= grub

CTL_BIN := target/release/caramos-ctl
UI_BIN := target/release/caramos-ui
SERVER_INSTALL_BIN := target/release/caramos-server-install
SERVER_BIN := target/release/caramos-server
NETBOOT_BIN := target/release/caramos-netboot
APP_CENTER_BIN := target/release/caramos-app-center
DRIVER_CHECK_BIN := target/release/caramos-driver-check
UPDATE_CENTER_BIN := target/release/caramos-update-center
HELP_BIN := target/release/caramos-help
TASK_MANAGER_BIN := target/release/caramos-task-manager
SETTINGS_BIN := target/release/caramos-settings
FREEZE_BIN := target/release/caramos-freeze
NETBOOT_GUI_BIN := target/release/caramos-netboot-gui

ifeq ($(EDITION),server)
STAGE_BINS := \
	--stage-bin $(CTL_BIN) \
	--stage-bin $(UI_BIN) \
	--stage-bin $(SERVER_INSTALL_BIN) \
	--stage-bin $(SERVER_BIN) \
	--stage-bin $(NETBOOT_BIN)
else ifeq ($(EDITION),education)
STAGE_BINS := \
	--stage-bin $(CTL_BIN) \
	--stage-bin $(UI_BIN) \
	--stage-bin $(APP_CENTER_BIN) \
	--stage-bin $(DRIVER_CHECK_BIN) \
	--stage-bin $(UPDATE_CENTER_BIN) \
	--stage-bin $(HELP_BIN) \
	--stage-bin $(TASK_MANAGER_BIN) \
	--stage-bin $(SETTINGS_BIN) \
	--stage-bin $(FREEZE_BIN) \
	--stage-bin $(NETBOOT_BIN) \
	--stage-bin $(NETBOOT_GUI_BIN)
else
STAGE_BINS := \
	--stage-bin $(CTL_BIN) \
	--stage-bin $(UI_BIN) \
	--stage-bin $(APP_CENTER_BIN) \
	--stage-bin $(DRIVER_CHECK_BIN) \
	--stage-bin $(UPDATE_CENTER_BIN) \
	--stage-bin $(HELP_BIN) \
	--stage-bin $(TASK_MANAGER_BIN) \
	--stage-bin $(SETTINGS_BIN)
endif

WORK_DIR ?= ./build
UI_OVERLAY_DIR := $(WORK_DIR)/ui_overlay
WALLPAPER_DIR ?= ./config/includes.chroot/usr/share/backgrounds
ASSETS_DIR ?= ./assets
INCLUDES_DIR ?= ./config/includes.chroot
ISO_OUT ?= $(WORK_DIR)/CaramOS-$(VERSION)-$(EDITION)-debian-trixie-amd64.iso

CAPT_DEB := $(firstword $(wildcard packages/printer-driver-captdriver/build/printer-driver-captdriver_*_amd64.deb))
ifeq ($(EDITION),server)
EXTRA_DEB_FLAGS :=
else
EXTRA_DEB_FLAGS := $(if $(CAPT_DEB),--extra-deb $(CAPT_DEB),)
endif

LIMINE_FLAGS := $(if $(LIMINE_DIR),--limine-dir $(LIMINE_DIR),)

.PHONY: all fmt check test build-bin captdriver stage-ui prune dry-run dry-run-all build release clean distclean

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
		--edition $(EDITION) \
		--bootloader $(BOOTLOADER) \
		--version-str $(VERSION) \
		--work-dir $(WORK_DIR)_dryrun_$(EDITION)_$(BOOTLOADER) \
		--includes-dir $(INCLUDES_DIR) \
		--extra-overlay $(UI_OVERLAY_DIR) \
		--output-iso $(WORK_DIR)_dryrun_$(EDITION)_$(BOOTLOADER)/CaramOS-$(VERSION)-$(EDITION)-debian-trixie-amd64.iso \
		$(STAGE_BINS) \
		$(EXTRA_DEB_FLAGS) \
		$(LIMINE_FLAGS)

dry-run-all: stage-ui
	$(MAKE) dry-run EDITION=desktop BOOTLOADER=grub
	$(MAKE) dry-run EDITION=education BOOTLOADER=grub
	$(MAKE) dry-run EDITION=server BOOTLOADER=grub
	$(MAKE) dry-run EDITION=desktop BOOTLOADER=limine

build: stage-ui
	sudo env "GITHUB_TOKEN=$${GITHUB_TOKEN:-}" $(CTL_BIN) build \
		--edition $(EDITION) \
		--bootloader $(BOOTLOADER) \
		--version-str $(VERSION) \
		--work-dir $(WORK_DIR)/$(EDITION) \
		--includes-dir $(INCLUDES_DIR) \
		--extra-overlay $(UI_OVERLAY_DIR) \
		--output-iso $(ISO_OUT) \
		$(STAGE_BINS) \
		$(EXTRA_DEB_FLAGS) \
		$(LIMINE_FLAGS)

release: stage-ui
	sudo env "GITHUB_TOKEN=$${GITHUB_TOKEN:-}" $(CTL_BIN) build \
		--release \
		--edition $(EDITION) \
		--bootloader $(BOOTLOADER) \
		--version-str $(VERSION) \
		--work-dir $(WORK_DIR)/$(EDITION) \
		--includes-dir $(INCLUDES_DIR) \
		--extra-overlay $(UI_OVERLAY_DIR) \
		--output-iso $(ISO_OUT) \
		$(STAGE_BINS) \
		$(EXTRA_DEB_FLAGS) \
		$(LIMINE_FLAGS)

clean:
	rm -rf $(WORK_DIR) $(WORK_DIR)_dryrun*

distclean: clean
	$(CARGO) clean
