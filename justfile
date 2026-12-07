# Build and test popcorn-pickle. Writes only under target/.
TOP := `git rev-parse --show-toplevel`

test *ARGS:
    cargo test --manifest-path {{TOP}}/Cargo.toml {{ARGS}}

lint:
    cargo clippy --manifest-path {{TOP}}/Cargo.toml --all-targets -- -D warnings
