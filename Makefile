.PHONY: dev test fmt fmt-check lint release check
dev:
	cargo run --locked -p bridge-cli -- --help
test:
	cargo test --workspace --locked
	PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s scripts -p 'test_*.py'
fmt:
	cargo fmt --all
fmt-check:
	cargo fmt --all -- --check
lint:
	cargo clippy --workspace --all-targets --locked -- -D warnings
release:
	cargo build --workspace --release --locked
check: fmt-check lint test
