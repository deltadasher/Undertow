PREFIX ?= /usr/local
DESTDIR ?=
CARGO_TARGET_DIR ?= target
APP_ID = io.github.deltadasher.Undertow

# Cargo may place a cross-compiled binary under its target triple.
RELEASE_DIR = $(CARGO_TARGET_DIR)/$(if $(CARGO_BUILD_TARGET),$(CARGO_BUILD_TARGET)/)release

build:
	python3 tools/build-release.py "$(CARGO_TARGET_DIR)"

# For packages and system-wide installs. A plain cargo install --path . needs none
# of this: undertow adds its own launcher entry the first time it is opened.
install: build
	install -Dm755 "$(RELEASE_DIR)/undertow" "$(DESTDIR)$(PREFIX)/bin/undertow"
	install -Dm644 "assets/$(APP_ID).desktop" "$(DESTDIR)$(PREFIX)/share/applications/$(APP_ID).desktop"
	install -Dm644 assets/undertow.svg "$(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/$(APP_ID).svg"
	install -Dm644 "assets/$(APP_ID).metainfo.xml" "$(DESTDIR)$(PREFIX)/share/metainfo/$(APP_ID).metainfo.xml"

uninstall:
	rm -f "$(DESTDIR)$(PREFIX)/bin/undertow" \
		"$(DESTDIR)$(PREFIX)/share/applications/$(APP_ID).desktop" \
		"$(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/$(APP_ID).svg" \
		"$(DESTDIR)$(PREFIX)/share/metainfo/$(APP_ID).metainfo.xml"

.PHONY: build install uninstall
