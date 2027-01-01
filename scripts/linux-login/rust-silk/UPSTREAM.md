# Vendored rust-silk

- Upstream: https://github.com/wangnov/rust-silk
- Commit: `7d4fd9eb265ac44b6d76bda4002d327651a022c0`
- License: BSD-3-Clause (see `LICENSE`); bundled SILK SDK C sources retain the
  Skype Limited copyright notices in `vendor/silk/`.
- Vendored scope: `Cargo.toml`, `Cargo.lock`, `build.rs`, `src/main.rs`,
  `LICENSE`, `README.md`, and `vendor/silk/` copied from the pinned commit.
- The Linux Docker image builds the CLI as `/opt/caligo/rust-silk` from this
  source with `cargo build --release --locked`. The CLI is used for both
  `silk_decoder` and `silk_encoder` (`--version` reports `silk-sdk 1.0.9.6`).
- Local Caligo changes to the vendored files: none.
