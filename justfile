lint:
     cargo clippy --workspace --all-targets --all-features -- -D warnings

test:
     cargo test --workspace

final-check:
     cargo fmt --all -- --check
     just lint
     just test

build-web:
     cd nes-wasm && wasm-pack build --release --target web --out-dir ../web/pkg --no-opt

test-web: build-web
     cd web/test && node smoke.mjs

run-web: build-web
     cargo run --bin serve