lint:
     cargo clippy --workspace --all-targets --all-features

test:
     cargo test --workspace

final-check:
     cargo fmt --all -- --check
     just lint
     just test