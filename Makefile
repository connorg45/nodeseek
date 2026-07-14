.PHONY: help build install test lint fmt clippy bench bench-corpus check clean dogfood

help:
	@echo "NodeSeek — structural code search and rewrite"
	@echo
	@echo "  make build         release build"
	@echo "  make install       cargo install the nodeseek binary"
	@echo "  make test          run the whole test suite"
	@echo "  make lint          fmt --check + clippy -D warnings"
	@echo "  make fmt           format the workspace"
	@echo "  make check         everything CI runs, locally"
	@echo "  make bench         criterion micro-benchmarks"
	@echo "  make bench-corpus  corpus benchmark against a pinned ripgrep clone"
	@echo "  make dogfood       run nodeseek's own lint rules over nodeseek"
	@echo "  make clean         remove target/"

build:
	cargo build --release --workspace

install:
	cargo install --path crates/nodeseek-cli

test:
	cargo test --workspace --all-targets
	cargo test --workspace --doc

fmt:
	cargo fmt --all

clippy:
	cargo clippy --all-targets --workspace -- -D warnings

lint:
	cargo fmt --all -- --check
	$(MAKE) clippy

# Everything CI runs. If this passes, CI passes.
check: lint test build dogfood

bench:
	cargo bench -p nodeseek-core

bench-corpus:
	./scripts/bench_corpus.sh

# nodeseek must lint its own source clean, including its own no-unwrap rule.
dogfood: build
	./target/release/nodeseek scan -r rules/ crates/

clean:
	cargo clean
