# make                          build the program
# sudo make install             install it for all users, in /usr/local
# make install PREFIX=~/.local  install it for yourself, without root
# make packages                 build the .rpm and .deb in a container
#
# DESTDIR is supported, for packaging it in other ways.

PREFIX ?= /usr/local
override PREFIX := $(patsubst ~/%,$(HOME)/%,$(PREFIX))
DESTDIR ?=
CARGO ?= cargo
CONTAINER ?= podman

BINDIR ?= $(PREFIX)/bin
DATADIR ?= $(PREFIX)/share
# systemd looks in different places for system-wide and personal services.
ifeq ($(PREFIX),$(HOME)/.local)
UNITDIR ?= $(DATADIR)/systemd/user
else
UNITDIR ?= $(PREFIX)/lib/systemd/user
endif

APP_ID := io.github.laukik27.linux-lasso
PROGRAM := target/release/linux-lasso
BUILDER := linux-lasso-builder

FILES = $(BINDIR)/linux-lasso \
	$(DATADIR)/applications/linux-lasso.desktop \
	$(DATADIR)/icons/hicolor/scalable/apps/linux-lasso.svg \
	$(DATADIR)/metainfo/$(APP_ID).metainfo.xml \
	$(DATADIR)/licenses/linux-lasso/LICENSE \
	$(UNITDIR)/linux-lasso.service

.PHONY: build install uninstall check packages clean

build:
	$(CARGO) build --release --locked

# Does not build, so that root needs no Rust: run `make` first.
install:
	@test -f $(PROGRAM) || { echo "Run 'make' first, without sudo."; exit 1; }
	install -Dm755 $(PROGRAM) "$(DESTDIR)$(BINDIR)/linux-lasso"
	install -Dm644 contrib/linux-lasso.desktop "$(DESTDIR)$(DATADIR)/applications/linux-lasso.desktop"
	install -Dm644 contrib/linux-lasso.svg "$(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/linux-lasso.svg"
	install -Dm644 contrib/$(APP_ID).metainfo.xml "$(DESTDIR)$(DATADIR)/metainfo/$(APP_ID).metainfo.xml"
	install -Dm644 LICENSE "$(DESTDIR)$(DATADIR)/licenses/linux-lasso/LICENSE"
	install -d "$(DESTDIR)$(UNITDIR)"
	sed 's|/usr/bin/|$(BINDIR)/|' contrib/linux-lasso.service > "$(DESTDIR)$(UNITDIR)/linux-lasso.service"
	chmod 644 "$(DESTDIR)$(UNITDIR)/linux-lasso.service"
	@echo
	@echo "Installed. To apply your rules from login on, run this without sudo:"
	@echo "  systemctl --user daemon-reload && systemctl --user enable --now linux-lasso"

uninstall:
	rm -f $(foreach file,$(FILES),"$(DESTDIR)$(file)")

check:
	$(CARGO) fmt --check
	$(CARGO) clippy --all-targets --locked -- -D warnings
	$(CARGO) test --locked
	desktop-file-validate contrib/linux-lasso.desktop
	appstreamcli validate --no-net contrib/$(APP_ID).metainfo.xml

# An older system in a container, as a program only runs on systems with the
# same or a newer glibc than the one it was built on.
packages:
	$(CONTAINER) build -t $(BUILDER) packaging
	mkdir -p dist
	$(CONTAINER) run --rm --security-opt label=disable \
		-v "$(CURDIR):/source:ro" -v "$(CURDIR)/dist:/dist" \
		-v $(BUILDER)-cache:/cache $(BUILDER)
	@ls -lh dist

clean:
	$(CARGO) clean
	rm -rf dist
