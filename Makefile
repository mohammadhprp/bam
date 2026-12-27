.PHONY: test build format
test:
	cargo test --locked
	cargo fmt --check
build:
	cargo build --locked --release
	sh scripts/bundle.sh
format:
	cargo fmt
