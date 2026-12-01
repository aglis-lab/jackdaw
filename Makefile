# Local development & build helpers for Jackdaw
SHELL := /bin/sh

JOBS ?= 4
HOST_TRIPLE := $(shell rustc -vV | sed -n 's/host: //p')
BIN_DIR ?= $(HOME)/.local/bin

# All user-facing binaries in the workspace:
#   - jackdaw               (GUI editor)
#   - jackdaw-rustc-wrapper (extension compiler shim)
#   - jd                    (CLI: new, import, open, doctor, clean, editor, mcp)
#   - jd-mcp                (stdio MCP server launched by `jd mcp`)
WORKSPACE_BINS := -p jackdaw -p jd -p jackdaw_mcp

.PHONY: help run build release run-release cli dylib run-dylib \
        install-local install-local-dev doctor fmt clippy test clean

help:
	@printf "Jackdaw local Makefile targets:\n\n"
	@printf "  make run               Build (dev) and launch the Jackdaw GUI\n"
	@printf "  make build             Build dev jackdaw + jd + jd-mcp into target/debug/\n"
	@printf "  make release           Build release jackdaw + jd + jd-mcp into target/release/\n"
	@printf "  make run-release       Build (if needed) and launch release Jackdaw GUI\n"
	@printf "  make cli               Build only jd + jd-mcp (fast, no Bevy compile)\n"
	@printf "  make run-dylib         Launch Jackdaw with live .jdext dylib support\n"
	@printf "  make install-local     Point $(BIN_DIR)/{jackdaw,jd} at target/release/\n"
	@printf "  make install-local-dev Point $(BIN_DIR)/{jackdaw,jd} at target/debug/\n"
	@printf "  make doctor            Run jd doctor from target/debug/\n"
	@printf "  make test              Run fast library unit tests\n"
	@printf "  make fmt               Check formatting across workspace\n"
	@printf "  make clippy            Run clippy across workspace\n"
	@printf "  make clean             Run cargo clean\n\n"
	@printf "Override parallelism with JOBS=<n> (default: JOBS=$(JOBS)).\n"

run:
	cargo run -j $(JOBS) --bin jackdaw

build:
	cargo build -j $(JOBS) $(WORKSPACE_BINS)

release:
	cargo build --release -j $(JOBS) $(WORKSPACE_BINS)

run-release: release
	./target/release/jackdaw

cli:
	cargo build -j $(JOBS) -p jd -p jackdaw_mcp

dylib:
	cargo build -j $(JOBS) $(WORKSPACE_BINS) --features jackdaw/dylib --target $(HOST_TRIPLE)

run-dylib:
	cargo run -j $(JOBS) --bin jackdaw --features dylib --target $(HOST_TRIPLE)

# On macOS, exec wrapper scripts preserve the real executable path inside target/
# so Jackdaw detects the local dev checkout and finds sibling binaries (jd-mcp, SDK).
install-local: release
	mkdir -p "$(BIN_DIR)"
	printf '#!/bin/sh\nexec "%s/target/release/jackdaw" "$$@"\n' "$(CURDIR)" > "$(BIN_DIR)/jackdaw"
	printf '#!/bin/sh\nexec "%s/target/release/jd" "$$@"\n' "$(CURDIR)" > "$(BIN_DIR)/jd"
	chmod +x "$(BIN_DIR)/jackdaw" "$(BIN_DIR)/jd"
	@printf "Installed wrapper scripts in $(BIN_DIR)/{jackdaw,jd} -> target/release/\n"

install-local-dev: build
	mkdir -p "$(BIN_DIR)"
	printf '#!/bin/sh\nexec "%s/target/debug/jackdaw" "$$@"\n' "$(CURDIR)" > "$(BIN_DIR)/jackdaw"
	printf '#!/bin/sh\nexec "%s/target/debug/jd" "$$@"\n' "$(CURDIR)" > "$(BIN_DIR)/jd"
	chmod +x "$(BIN_DIR)/jackdaw" "$(BIN_DIR)/jd"
	@printf "Installed wrapper scripts in $(BIN_DIR)/{jackdaw,jd} -> target/debug/\n"

doctor: cli
	./target/debug/jd doctor

test:
	cargo test -j $(JOBS) --workspace --lib

fmt:
	cargo fmt --all -- --check

clippy:
	cargo clippy -j $(JOBS) --workspace -- -D warnings

clean:
	cargo clean
