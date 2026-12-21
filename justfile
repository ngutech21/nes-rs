lint:
     cargo clippy --workspace --all-targets --all-features -- -D warnings

test:
     cargo test --workspace

final-check:
     cargo fmt --all -- --check
     just lint
     just test

WASM_PACK_VERSION := "0.15.2"

install-wasm-pack:
     @[ "$(.tools/bin/wasm-pack --version 2>/dev/null)" = "wasm-pack {{WASM_PACK_VERSION}}" ] || cargo install --locked --root .tools wasm-pack@{{WASM_PACK_VERSION}}

build-web: install-wasm-pack
     @printf "document.getElementById('version').textContent = '%s';\n" "$(git rev-parse --short HEAD 2>/dev/null || echo dev)" > web/version.js
     cd nes-wasm && ../.tools/bin/wasm-pack build --release --target web --out-dir ../web/pkg --no-opt

test-web: build-web
     cd web/test && node smoke.mjs

run-web: build-web
     cargo run --bin serve