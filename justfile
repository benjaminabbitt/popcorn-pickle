# Build and test popcorn-pickle. `test` and `lint` write only under target/;
# `casts` rewrites samples/.
TOP := `git rev-parse --show-toplevel`

test *ARGS:
    cargo test --manifest-path {{TOP}}/Cargo.toml {{ARGS}}

lint:
    cargo clippy --manifest-path {{TOP}}/Cargo.toml --all-targets -- -D warnings

# Re-record samples/ from tests/features (the dogfood scenarios), and render
# each cast as a GIF beside it with agg.
casts:
    #!/usr/bin/env sh
    set -eu
    if ! command -v agg >/dev/null; then
        echo "agg is missing; install it with: cargo install --locked --git https://github.com/asciinema/agg" >&2
        exit 1
    fi
    rm -rf {{TOP}}/samples
    POPCORN_CASTS={{TOP}}/samples cargo test --manifest-path {{TOP}}/Cargo.toml --test recording
    find {{TOP}}/samples -name '*.cast' | while read -r cast; do
        agg -q --theme github-dark --font-size 28 --speed 2 --idle-time-limit 2 \
            --last-frame-duration 5 "$cast" "${cast%.cast}.gif"
    done
