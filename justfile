lint:
     cargo clippy --all-targets --all-features

test:
     cargo test

final-check:
     cargo fmt --all -- --check
     just lint
     just test