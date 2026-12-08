# Enzo — build and install the desktop app.
#
#   make build     release bundle (.app)
#   make install   build, then copy it to /Applications
#   make dev       run against the Vite dev server

APP_NAME    := Enzo
BUNDLE_DIR  := target/release/bundle/macos
INSTALL_DIR ?= /Applications

.PHONY: build install dev test server proxy clean icons

## Release bundle. Slow the first time: it bootstraps workspaces and vendors helpers.
build:
	npm run client:bundle

## Copy the built bundle into INSTALL_DIR (override with INSTALL_DIR=~/Applications).
install:
	@set -e; app=$$(ls -d $(BUNDLE_DIR)/*.app 2>/dev/null | head -1); \
	if [ -z "$$app" ]; then \
		echo "No .app bundle in $(BUNDLE_DIR). Run 'make build' first."; exit 1; \
	fi; \
	name=$$(basename "$$app"); \
	echo "Installing $$name to $(INSTALL_DIR)"; \
	rm -rf "$(INSTALL_DIR)/$$name"; \
	ditto "$$app" "$(INSTALL_DIR)/$$name"; \
	echo "Done. Launch with: open \"$(INSTALL_DIR)/$$name\""

## Dev run against localhost:1420, with hot reload for the frontend.
dev:
	npm run client:dev

## Rust and TypeScript tests.
test:
	cargo test --workspace --features wry
	npx tsc --noEmit -p apps/yaak-client/tsconfig.json
	npx vp test --run apps/yaak-client

## Execution server on :24080.
server:
	cargo run -p enzo-server

## System proxy bundle.
proxy:
	npm run proxy:dev

## Remove build output.
clean:
	rm -rf target dist

## Regenerate icons from crates-tauri/yaak-app-client/icons/enzo*.svg.
icons:
	npm run icons
