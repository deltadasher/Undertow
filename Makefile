PREFIX ?= /usr/local
DESTDIR ?=
CARGO_TARGET_DIR ?= target

# Cargo may place a cross-compiled binary under its target triple.
RELEASE_DIR = $(CARGO_TARGET_DIR)/$(if $(CARGO_BUILD_TARGET),$(CARGO_BUILD_TARGET)/)release

build:
	cargo build --locked --release --target-dir "$(CARGO_TARGET_DIR)"

# For packages and system-wide installs. A plain cargo install --path . needs none
# of this: undertow adds its own launcher entry the first time it is opened.
install: build
	install -Dm755 "$(RELEASE_DIR)/undertow" "$(DESTDIR)$(PREFIX)/bin/undertow"
	install -Dm644 assets/undertow.desktop "$(DESTDIR)$(PREFIX)/share/applications/undertow.desktop"
	install -Dm644 assets/undertow.svg "$(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/undertow.svg"

uninstall:
	rm -f "$(DESTDIR)$(PREFIX)/bin/undertow" "$(DESTDIR)$(PREFIX)/share/applications/undertow.desktop" \
		"$(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/undertow.svg"

.PHONY: build install uninstall
