# OPad top-level Makefile
# Implements packaging and build-from-source requirements (B-1..B-4, L-1).

SHELL := /bin/bash
.SHELLFLAGS := -euo pipefail -c

# System install paths (GNU autotools style, B-1)
PREFIX ?= /usr/local
DESTDIR ?=
BINDIR ?= $(PREFIX)/bin
DATADIR ?= $(PREFIX)/share
LIBDIR ?= $(PREFIX)/lib
SYSTEMDUSERDIR ?= $(LIBDIR)/systemd/user
UDEVRULESDIR ?= /usr/lib/udev/rules.d
APPLICATIONSDIR ?= $(DATADIR)/applications
AUTOSTARTDIR ?= /etc/xdg/autostart
INSTALL_ORIGIN ?= source

# User install paths (~/.local layout, B-2)
PREFIX_USER ?= $(HOME)/.local
BINDIR_USER ?= $(PREFIX_USER)/bin
DATADIR_USER ?= $(PREFIX_USER)/share
APPLICATIONSDIR_USER ?= $(DATADIR_USER)/applications
SYSTEMDUSERDIR_USER ?= $(HOME)/.config/systemd/user
AUTOSTARTDIR_USER ?= $(HOME)/.config/autostart
LIBDIR_USER ?= $(PREFIX_USER)/lib
INSTALL_ORIGIN_USER ?= user

# Build tools & flags
CARGO ?= cargo
CARGO_FLAGS ?= --release
NODE ?= node
PNPM ?= pnpm

# tosu source build configuration (B-4)
TOSU_REPO ?= https://github.com/KotRikD/tosu.git
TOSU_VERSION ?= v4.27.0
# The commit TOSU_VERSION names upstream, checked after every clone: a tag
# can be moved, a commit cannot (D3-14). Change both together.
TOSU_COMMIT ?= ebf3d22b36e535133ff026feded2c3730df1500d
# The Node release tosu's lockfile makes pkg embed in the standalone binary.
# The build checks the binary against it and tosu-notices takes Node's LICENSE
# from this tag, so the notices name the runtime that ships (X1-37).
TOSU_NODE_VERSION ?= v24.23.0
TOSU_SRC_DIR ?= build/tosu-src
TOSU_BUILD_DIR ?= build/tosu
# 1: standalone tosu binary via @yao-pkg/pkg (downloads a Node 24 base binary
# at build time; used for .deb/.rpm/AppImage). 0: dist/ plus a wrapper that
# runs the system `node`, which must be 24.x (Arch, see PKGBUILD).
TOSU_STANDALONE ?= 1

TARGET_DIR ?= desktop/target/release
BINS := opad-daemon opad-gui opadctl

# The workspace version, and its RPM form: a SemVer pre-release "-rc.1" must be
# "~rc.1" to sort before the final release
APP_VERSION := $(shell sed -n 's/^version = "\([^"]*\)".*/\1/p' desktop/Cargo.toml | head -n 1)
RPM_VERSION := $(subst -,~,$(APP_VERSION))

.PHONY: pkg-files all tosu firmware install install-user uninstall uninstall-user check clean appimage deb rpm packages notices tosu-source tosu-notices lvgl espflash lazer-calculator lazer-calculator-source release-local feed-local lab-ci push hooks

# L-4: Build AppDir / AppImage
appimage: all notices
	packaging/linux/appimage/build_appimage.sh

# L-3: Build Debian package (.deb)
deb: all tosu notices pkg-files
	cd desktop && cargo deb -p opad-gui --no-build -o ../dist/

# L-3: Build RPM package (.rpm)
rpm: all tosu notices pkg-files
	cd desktop/gui && cargo generate-rpm --auto-req disabled -s 'version = "$(RPM_VERSION)"' -o ../../dist/

# The systemd unit and desktop entry the .deb and .rpm install, rendered
# for /usr/bin from their one template each
pkg-files:
	@mkdir -p build/pkg
	sed 's|@BINDIR@|/usr/bin|g' packaging/linux/systemd-user/opad-daemon.service.in > build/pkg/opad-daemon.service
	sed 's|@BINDIR@|/usr/bin|g' packaging/linux/opad.desktop.in > build/pkg/opad.desktop

# Build all packages
packages:
	./scripts/release/build_packages.sh

# B-2: Default target - release-build desktop binaries
all:
	$(CARGO) build $(CARGO_FLAGS) --manifest-path desktop/Cargo.toml --bins

# Portable native code in the standalone tosu. Upstream's prebuilt lazer pp
# calculator is built on ubuntu-latest and needs glibc 2.38, and tosu's own
# tsprocess addon needs the build host's glibc and libstdc++, so a tosu built
# as-is fails to start on Ubuntu 22.04, Debian 12 and RHEL 9. With
# TOSU_PORTABLE=1 the calculator is rebuilt in almalinux:8 (needs docker) and
# tsprocess is compiled with zig for glibc $(TOSU_GLIBC) and a static libc++.
TOSU_PORTABLE ?= 1
TOSU_GLIBC ?= 2.28
ZIG ?= zig
LAZER_DIR ?= build/lazer-calculator
# The calculator version the tosu tree pins (@tosuapp/lazer-calculator-prebuilt)
LAZER_VERSION = $(shell sed -n 's/.*"@tosuapp\/lazer-calculator-prebuilt": "\([^"]*\)".*/\1/p' $(TOSU_SRC_DIR)/packages/tosu/package.json 2>/dev/null)
LAZER_REPO ?= https://github.com/tosuapp/lazer-calculator.git

lazer-calculator:
	@test -n "$(LAZER_VERSION)" || { echo "No lazer-calculator version in $(TOSU_SRC_DIR) (clone tosu first: make tosu)" >&2; exit 1; }
	@if [ ! -d "$(LAZER_DIR)/src" ]; then \
		git clone --depth 1 --branch v$(LAZER_VERSION) $(LAZER_REPO) "$(LAZER_DIR)/src"; \
	fi
	@test "$$(git -C "$(LAZER_DIR)/src" describe --tags --exact-match 2>/dev/null)" = "v$(LAZER_VERSION)" || \
		{ echo "$(LAZER_DIR)/src is not at v$(LAZER_VERSION): delete that clone so it is fetched again" >&2; exit 1; }
	docker run --rm -v "$(abspath $(LAZER_DIR)/src):/src" \
		-v "$(abspath scripts/release/lazer-calculator/build-in-container.sh):/build.sh:ro" \
		almalinux:8 /build.sh
	install -m 644 "$(LAZER_DIR)/src/lib/native/dist/binding.node" "$(LAZER_DIR)/binding.node"
	@echo "✓ lazer-calculator $(LAZER_VERSION) in $(LAZER_DIR)/binding.node"

# LGPL-3.0 corresponding source for the rebuilt calculator
LAZER_SOURCE_TARBALL ?= dist/Source-lazer-calculator-$(LAZER_VERSION).tar.gz
lazer-calculator-source:
	@test -d "$(LAZER_DIR)/src" || $(MAKE) lazer-calculator
	@mkdir -p "$(dir $(LAZER_SOURCE_TARBALL))"
	git -C "$(LAZER_DIR)/src" archive --format=tar.gz --prefix=lazer-calculator-$(LAZER_VERSION)/ \
		-o "$(abspath $(LAZER_SOURCE_TARBALL))" v$(LAZER_VERSION)
	@echo "✓ $(LAZER_SOURCE_TARBALL)"

# B-4: Build tosu from source into build/tosu/
tosu:
	@mkdir -p $(TOSU_BUILD_DIR)
	@if [ ! -d "$(TOSU_SRC_DIR)" ]; then \
		echo "Cloning tosu source ($(TOSU_VERSION)) from $(TOSU_REPO)..."; \
		git clone --depth 1 --branch $(TOSU_VERSION) $(TOSU_REPO) $(TOSU_SRC_DIR); \
	fi
	@test "$$(git -C $(TOSU_SRC_DIR) rev-parse HEAD)" = "$(TOSU_COMMIT)" || \
		{ echo "$(TOSU_SRC_DIR) is not at $(TOSU_VERSION) ($(TOSU_COMMIT)); remove it to clone again" >&2; exit 1; }
	@echo "Building tosu from source..."
ifeq ($(TOSU_STANDALONE)$(TOSU_PORTABLE),11)
	@mkdir -p build/zigcc
	@printf '#!/bin/sh\nexec $(ZIG) cc -target x86_64-linux-gnu.$(TOSU_GLIBC) "$$@"\n' > build/zigcc/cc
	@printf '#!/bin/sh\nexec $(ZIG) c++ -target x86_64-linux-gnu.$(TOSU_GLIBC) "$$@"\n' > build/zigcc/c++
	@chmod +x build/zigcc/cc build/zigcc/c++
	# tsprocess builds itself on install, and its C++20 (<format>) needs a newer
	# libc++ than Ubuntu 22.04's g++ 11 has, so the install uses zig too
	cd $(TOSU_SRC_DIR) && CC="$(abspath build/zigcc/cc)" CXX="$(abspath build/zigcc/c++)" \
		LINK="$(abspath build/zigcc/c++)" $(PNPM) install --frozen-lockfile
else
	cd $(TOSU_SRC_DIR) && $(PNPM) install --frozen-lockfile
endif
	rm -rf $(TOSU_BUILD_DIR)/dist $(TOSU_BUILD_DIR)/tosu
ifeq ($(TOSU_STANDALONE),1)
ifeq ($(TOSU_PORTABLE),1)
	cd $(TOSU_SRC_DIR)/packages/tsprocess && CC="$(abspath build/zigcc/cc)" CXX="$(abspath build/zigcc/c++)" \
		LINK="$(abspath build/zigcc/c++)" npx --no-install node-gyp rebuild
	$(MAKE) lazer-calculator
	# Replace the npm prebuilt (rm first: pnpm hard-links it to its store)
	for d in $(TOSU_SRC_DIR)/node_modules/.pnpm/@tosuapp+lazer-calculator-linux-x64@*/node_modules/@tosuapp/lazer-calculator-linux-x64; do \
		rm -f "$$d/binding.node" && cp "$(LAZER_DIR)/binding.node" "$$d/binding.node"; \
	done
endif
	# Self-contained binary with Node 24 built in (upstream's own release
	# recipe): tosu needs Node >=24.14 <25, which Debian/Ubuntu/Fedora do not ship
	cd $(TOSU_SRC_DIR) && $(PNPM) --filter tosu run compile:linux
	install -m 755 $(TOSU_SRC_DIR)/packages/tosu/dist/tosu $(TOSU_BUILD_DIR)/tosu
	@grep -a -q "node-$(TOSU_NODE_VERSION)\." $(TOSU_BUILD_DIR)/tosu || \
		{ echo "$(TOSU_BUILD_DIR)/tosu does not embed Node $(TOSU_NODE_VERSION): set TOSU_NODE_VERSION to the one it does and run 'make tosu-notices'" >&2; exit 1; }
else
	cd $(TOSU_SRC_DIR) && $(PNPM) --filter tosu run genver && $(PNPM) --filter tosu run ts:compile
	mkdir -p $(TOSU_BUILD_DIR)/dist
	cp -r $(TOSU_SRC_DIR)/packages/tosu/dist/* $(TOSU_BUILD_DIR)/dist/
	# dist/index.js is an ES module; without this Node parses it as CommonJS
	printf '{"type":"module"}\n' > $(TOSU_BUILD_DIR)/dist/package.json
	@printf '#!/bin/sh\nDIR="$$(cd "$$(dirname "$$0")" && pwd)"\nif [ -f "$$DIR/index.js" ]; then\n  exec node "$$DIR/index.js" "$$@"\nelif [ -f "$$DIR/dist/index.js" ]; then\n  exec node "$$DIR/dist/index.js" "$$@"\nelse\n  echo "tosu: index.js not found in $$DIR" >&2\n  exit 1\nfi\n' > $(TOSU_BUILD_DIR)/tosu
	@chmod +x $(TOSU_BUILD_DIR)/tosu
endif
	# The version actually built (checked against TOSU_COMMIT above), so a
	# build left from an older pin is told apart from this one (X1-08)
	printf '%s\n' "$(TOSU_VERSION:v%=%)" > $(TOSU_BUILD_DIR)/VERSION
	install -m 644 licenses/tosu/NOTICE $(TOSU_BUILD_DIR)/NOTICE
	install -m 644 licenses/tosu/LICENSE $(TOSU_BUILD_DIR)/LICENSE
	install -m 644 licenses/tosu/THIRD_PARTY_NOTICES.txt $(TOSU_BUILD_DIR)/THIRD_PARTY_NOTICES.txt
	@echo "✓ tosu built successfully in $(TOSU_BUILD_DIR)"

# LGPL-3.0 corresponding source for the bundled tosu: upstream's tree at the
# exact tag we build, lockfile included, published with every release.
TOSU_SOURCE_TARBALL ?= dist/Source-tosu-$(TOSU_VERSION:v%=%).tar.gz
tosu-source:
	@if [ ! -d "$(TOSU_SRC_DIR)" ]; then \
		git clone --depth 1 --branch $(TOSU_VERSION) $(TOSU_REPO) $(TOSU_SRC_DIR); \
	fi
	@test "$$(git -C $(TOSU_SRC_DIR) describe --tags --exact-match)" = "$(TOSU_VERSION)" || \
		{ echo "$(TOSU_SRC_DIR) is not at $(TOSU_VERSION)" >&2; exit 1; }
	@test "$$(git -C $(TOSU_SRC_DIR) rev-parse HEAD)" = "$(TOSU_COMMIT)" || \
		{ echo "$(TOSU_SRC_DIR) is not at $(TOSU_VERSION) ($(TOSU_COMMIT))" >&2; exit 1; }
	@mkdir -p "$(dir $(TOSU_SOURCE_TARBALL))"
	git -C $(TOSU_SRC_DIR) archive --format=tar.gz --prefix=tosu-$(TOSU_VERSION:v%=%)/ \
		-o "$(abspath $(TOSU_SOURCE_TARBALL))" $(TOSU_VERSION)
	@echo "✓ $(TOSU_SOURCE_TARBALL)"

# Regenerate licenses/tosu/THIRD_PARTY_NOTICES.txt after a TOSU_VERSION bump
# or a TOSU_NODE_VERSION change: tosu's npm production dependencies plus the
# embedded Node runtime's LICENSE (which covers the OpenSSL, ICU, libuv and V8
# it embeds), from that release's tag. Needs the network.
tosu-notices:
	cd $(TOSU_SRC_DIR) && $(PNPM) install --frozen-lockfile
	curl -fsSL -o build/node-LICENSE https://raw.githubusercontent.com/nodejs/node/$(TOSU_NODE_VERSION)/LICENSE
	python3 scripts/release/tosu_notices.py --src $(TOSU_SRC_DIR) --node-license build/node-LICENSE \
		--version $(TOSU_VERSION:v%=%) --out licenses/tosu/THIRD_PARTY_NOTICES.txt

# B-2: Build firmware with ESP-IDF, cleanly skipped if absent
firmware:
	@if command -v idf.py >/dev/null 2>&1; then \
		echo "Building firmware with ESP-IDF..."; \
		idf.py -C firmware build; \
	else \
		echo "ESP-IDF (idf.py) not found in PATH; skipping firmware build."; \
	fi

# B-1, B-2, L-1: Install into $(DESTDIR)$(PREFIX) using system layout
install: all
	install -d "$(DESTDIR)$(BINDIR)"
	for bin in $(BINS); do \
		install -m 755 "$(TARGET_DIR)/$$bin" "$(DESTDIR)$(BINDIR)/$$bin"; \
	done
	install -d "$(DESTDIR)$(SYSTEMDUSERDIR)"
	sed 's|@BINDIR@|$(BINDIR)|g' packaging/linux/systemd-user/opad-daemon.service.in > "$(DESTDIR)$(SYSTEMDUSERDIR)/opad-daemon.service"
	chmod 644 "$(DESTDIR)$(SYSTEMDUSERDIR)/opad-daemon.service"
	install -d "$(DESTDIR)$(APPLICATIONSDIR)"
	sed 's|@BINDIR@|$(BINDIR)|g' packaging/linux/opad.desktop.in > "$(DESTDIR)$(APPLICATIONSDIR)/opad.desktop"
	chmod 644 "$(DESTDIR)$(APPLICATIONSDIR)/opad.desktop"
	install -d "$(DESTDIR)$(AUTOSTARTDIR)"
	sed 's|/usr/bin/opad-gui|$(BINDIR)/opad-gui|g' packaging/linux/xdg-autostart/opad-gui.desktop > "$(DESTDIR)$(AUTOSTARTDIR)/opad-gui.desktop"
	chmod 644 "$(DESTDIR)$(AUTOSTARTDIR)/opad-gui.desktop"
	install -d "$(DESTDIR)$(UDEVRULESDIR)"
	install -m 644 packaging/linux/udev/70-opad.rules "$(DESTDIR)$(UDEVRULESDIR)/70-opad.rules"
	install -d "$(DESTDIR)$(LIBDIR)/opad"
	if [ -f "$(ESPFLASH_DIR)/espflash" ]; then \
		install -Dm755 "$(ESPFLASH_DIR)/espflash" "$(DESTDIR)$(LIBDIR)/opad/bin/espflash"; \
	fi
	printf '%s\n' "$(INSTALL_ORIGIN)" > "$(DESTDIR)$(LIBDIR)/opad/install-origin"
	chmod 644 "$(DESTDIR)$(LIBDIR)/opad/install-origin"
	install -m 755 packaging/linux/uninstall-cleanup.sh "$(DESTDIR)$(LIBDIR)/opad/uninstall-cleanup"
	@if [ -d "packaging/linux/icons" ]; then \
		install -d "$(DESTDIR)$(DATADIR)/icons"; \
		cp -r packaging/linux/icons/* "$(DESTDIR)$(DATADIR)/icons/"; \
	fi
	@if [ -d "$(TOSU_BUILD_DIR)" ]; then \
		echo "Installing bundled tosu to $(DESTDIR)$(LIBDIR)/opad/tosu..."; \
		install -d "$(DESTDIR)$(LIBDIR)/opad/tosu"; \
		if [ -d "$(TOSU_BUILD_DIR)/dist" ]; then cp -r $(TOSU_BUILD_DIR)/dist/. "$(DESTDIR)$(LIBDIR)/opad/tosu/"; fi; \
		install -m 755 "$(TOSU_BUILD_DIR)/tosu" "$(DESTDIR)$(LIBDIR)/opad/tosu/tosu"; \
		install -m 644 licenses/tosu/VERSION "$(DESTDIR)$(LIBDIR)/opad/tosu/VERSION"; \
		install -m 644 licenses/tosu/NOTICE "$(DESTDIR)$(LIBDIR)/opad/tosu/NOTICE"; \
		install -m 644 licenses/tosu/LICENSE "$(DESTDIR)$(LIBDIR)/opad/tosu/LICENSE"; \
		install -m 644 licenses/tosu/THIRD_PARTY_NOTICES.txt "$(DESTDIR)$(LIBDIR)/opad/tosu/THIRD_PARTY_NOTICES.txt"; \
	fi

# B-2: Install into ~/.local layout (replaces install.sh)
install-user: all
	install -d "$(BINDIR_USER)"
	for bin in $(BINS); do \
		install -m 755 "$(TARGET_DIR)/$$bin" "$(BINDIR_USER)/$$bin"; \
	done
	install -d "$(SYSTEMDUSERDIR_USER)"
	sed 's|@BINDIR@|$(BINDIR_USER)|g' packaging/linux/systemd-user/opad-daemon.service.in > "$(SYSTEMDUSERDIR_USER)/opad-daemon.service"
	chmod 644 "$(SYSTEMDUSERDIR_USER)/opad-daemon.service"
	install -d "$(APPLICATIONSDIR_USER)"
	sed 's|@BINDIR@|$(BINDIR_USER)|g' packaging/linux/opad.desktop.in > "$(APPLICATIONSDIR_USER)/opad.desktop"
	chmod 644 "$(APPLICATIONSDIR_USER)/opad.desktop"
	install -d "$(AUTOSTARTDIR_USER)"
	sed 's|@BINDIR@|$(BINDIR_USER)|g' packaging/linux/xdg-autostart/opad-gui.desktop.in > "$(AUTOSTARTDIR_USER)/opad-gui.desktop"
	chmod 644 "$(AUTOSTARTDIR_USER)/opad-gui.desktop"
	install -d "$(LIBDIR_USER)/opad"
	printf '%s\n' "$(INSTALL_ORIGIN_USER)" > "$(LIBDIR_USER)/opad/install-origin"
	chmod 644 "$(LIBDIR_USER)/opad/install-origin"
	@if [ -d "$(TOSU_BUILD_DIR)" ]; then \
		echo "Installing bundled tosu to $(LIBDIR_USER)/opad/tosu..."; \
		install -d "$(LIBDIR_USER)/opad/tosu"; \
		if [ -d "$(TOSU_BUILD_DIR)/dist" ]; then cp -r $(TOSU_BUILD_DIR)/dist/. "$(LIBDIR_USER)/opad/tosu/"; fi; \
		install -m 755 "$(TOSU_BUILD_DIR)/tosu" "$(LIBDIR_USER)/opad/tosu/tosu"; \
		install -m 644 licenses/tosu/VERSION "$(LIBDIR_USER)/opad/tosu/VERSION"; \
		install -m 644 licenses/tosu/NOTICE "$(LIBDIR_USER)/opad/tosu/NOTICE"; \
		install -m 644 licenses/tosu/LICENSE "$(LIBDIR_USER)/opad/tosu/LICENSE"; \
		install -m 644 licenses/tosu/THIRD_PARTY_NOTICES.txt "$(LIBDIR_USER)/opad/tosu/THIRD_PARTY_NOTICES.txt"; \
	fi
	@echo ""
	@echo "=== User installation finished ==="
	@echo "Binaries installed to: $(BINDIR_USER)"
	@echo "To enable and start the daemon:"
	@echo "  systemctl --user daemon-reload"
	@echo "  systemctl --user enable --now opad-daemon.service"
	@echo "To grant non-root access to the pad (if not already done):"
	@echo "  sudo cp packaging/linux/udev/70-opad.rules /etc/udev/rules.d/"
	@echo "  sudo udevadm control --reload-rules && sudo udevadm trigger"

# B-2: Remove everything placed by install
uninstall:
	for bin in $(BINS); do \
		rm -f "$(DESTDIR)$(BINDIR)/$$bin"; \
	done
	rm -f "$(DESTDIR)$(SYSTEMDUSERDIR)/opad-daemon.service"
	rm -f "$(DESTDIR)$(APPLICATIONSDIR)/opad.desktop"
	rm -f "$(DESTDIR)$(AUTOSTARTDIR)/opad-gui.desktop"
	rm -f "$(DESTDIR)$(UDEVRULESDIR)/70-opad.rules"
	rm -rf "$(DESTDIR)$(LIBDIR)/opad"
	@echo "✓ Uninstall complete."

uninstall-user:
	for bin in $(BINS); do \
		rm -f "$(BINDIR_USER)/$$bin"; \
	done
	rm -f "$(SYSTEMDUSERDIR_USER)/opad-daemon.service"
	rm -f "$(APPLICATIONSDIR_USER)/opad.desktop"
	rm -f "$(AUTOSTARTDIR_USER)/opad-gui.desktop"
	rm -rf "$(LIBDIR_USER)/opad"
	@echo "✓ User uninstall complete."

# Every installer, unsigned, into dist-local/, in containers (Linux host with
# docker); see scripts/release/release_local.sh and
# docs/specs/release-and-updates.md §11
release-local:
	scripts/release/release_local.sh

# Serve an update feed over dist-local/ on 127.0.0.1:8000, signed with the
# test key, to update an installed OPad from it
feed-local:
	scripts/release/feed_local.sh

# B-2: Verification target
# The espflash the packages bundle (lib/opad/bin/espflash), pinned and
# checksummed: opadctl and the updater drive it, and a different version once
# silently stopped resetting the S3 out of download mode.
ESPFLASH_VERSION ?= 4.6.0
# The commit v$(ESPFLASH_VERSION) names upstream: the releases build espflash
# from source and check it after cloning (X1-30). Change both together.
ESPFLASH_COMMIT ?= c1fb39939c1b5880b2aec7f43063f19689d5b00a
ESPFLASH_SHA256 ?= c4fcfa32ddc3155608f003a230e6f3c184eff9641ec9cfa8eb54f1b515d403e7
ESPFLASH_DIR ?= build/espflash
espflash:
	@mkdir -p "$(ESPFLASH_DIR)"
	curl -fsSL -o "$(ESPFLASH_DIR)/espflash.zip" \
		https://github.com/esp-rs/espflash/releases/download/v$(ESPFLASH_VERSION)/espflash-x86_64-unknown-linux-gnu.zip
	echo "$(ESPFLASH_SHA256)  $(ESPFLASH_DIR)/espflash.zip" | sha256sum -c -
	cd "$(ESPFLASH_DIR)" && unzip -o -q espflash.zip espflash && chmod 755 espflash && rm espflash.zip
	@echo "✓ espflash $(ESPFLASH_VERSION) in $(ESPFLASH_DIR)"

# LVGL for the Designer's live preview without ESP-IDF, at the version the
# firmware pins in firmware/dependencies.lock. Build with
# OPAD_LVGL_DIR=$(abspath $(LVGL_DIR)) to use it.
LVGL_VERSION := $(shell sed -n '/^  lvgl\/lvgl:/,/^    version:/s/^    version: //p' firmware/dependencies.lock)
LVGL_DIR ?= build/lvgl
lvgl:
	@test -n "$(LVGL_VERSION)" || { echo "No lvgl/lvgl version in firmware/dependencies.lock" >&2; exit 1; }
	@if [ -d "$(LVGL_DIR)" ]; then \
		echo "LVGL already at $(LVGL_DIR)"; \
	else \
		git clone --depth 1 --branch v$(LVGL_VERSION) https://github.com/lvgl/lvgl.git "$(LVGL_DIR)"; \
	fi
	@test "$$(git -C "$(LVGL_DIR)" describe --tags --exact-match 2>/dev/null)" = "v$(LVGL_VERSION)" || \
		{ echo "$(LVGL_DIR) is not at v$(LVGL_VERSION) (firmware/dependencies.lock): delete that clone so it is fetched again" >&2; exit 1; }

# Licences of every Rust crate in the shipped binaries (desktop/about.toml).
# Needs cargo-about: cargo install cargo-about --locked --features cli
NOTICES_OUT ?= dist/THIRD_PARTY_NOTICES.html
notices:
	@mkdir -p "$(dir $(NOTICES_OUT))"
	# The notices cover every platform's crates, and a build only downloads its own
	$(CARGO) fetch --locked --manifest-path desktop/Cargo.toml
	cd desktop && $(CARGO) about generate --offline --fail about.hbs -o "$(abspath $(NOTICES_OUT))"
	@echo "✓ $(NOTICES_OUT)"

check:
	$(CARGO) fmt --manifest-path desktop/Cargo.toml --all -- --check
	$(CARGO) clippy --manifest-path desktop/Cargo.toml --all-targets -- -D warnings
	$(CARGO) test --manifest-path desktop/Cargo.toml
	$(CARGO) deny --manifest-path desktop/Cargo.toml --all-features check
	./firmware/test/host/run_tests.sh
	sh packaging/linux/test/test_uninstall_cleanup.sh
	python3 scripts/release/check_versions.py
	@echo "✓ All checks passed!"

# All of CI on the lab's mini PC for HEAD (scripts/ci/lab-ci.sh). main goes
# to GitHub only once it passed: `make push` runs it and pushes, and the
# pre-push hook (`make hooks`) refuses a main the lab has not passed.
lab-ci:
	scripts/ci/lab-ci.sh HEAD

push:
	scripts/ci/lab-ci.sh main
	git push origin main

hooks:
	git config core.hooksPath scripts/git-hooks
	@echo "✓ pre-push hook on: main is pushed only after the lab's CI passed it"

# B-2: Clean build artifacts
clean:
	$(CARGO) clean --manifest-path desktop/Cargo.toml
	rm -rf build/
