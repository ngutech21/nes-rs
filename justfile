lint:
     cargo clippy --workspace --all-targets --all-features

test:
     cargo test --workspace

final-check:
     cargo fmt --all -- --check
     just lint
     just test

web-build:
     cd nes-wasm && wasm-pack build --target web --out-dir ../web/pkg --no-opt

web-serve: web-build
     cd web && python3 -m http.server 8080