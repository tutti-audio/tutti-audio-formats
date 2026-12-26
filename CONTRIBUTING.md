# Contributing to tutti-audio-formats

## What belongs here

One crate per audio file format, named for it. A crate converts between samples and the bytes of
its format, and follows the format's published specification, which its README names. It keeps the
four promises in the [README](README.md#what-every-format-crate-promises).

## Levels

| Level | Crates | Depends on |
|---|---|---|
| Shared parts | `tutti-audio-file` | tutti-buffers |
| Formats | `tutti-aiff`, `tutti-flac`, `tutti-mp3`, `tutti-vorbis`, `tutti-wav` | `tutti-audio-file`, tutti-buffers, tutti-units |

A format crate depends on no other format crate. What several formats need is written once, in
`tutti-audio-file`. What a format needs of a sample or a channel map is added to tutti-buffers.

## Checks

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo clippy --workspace --all-targets --no-default-features --locked -- -D warnings
cargo test --workspace --all-features --locked
cargo test --workspace --no-default-features --lib --tests --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --no-default-features --locked
cargo build --workspace --no-default-features --target x86_64-unknown-none --locked
cargo deny check
```

`.github/workflows/ci.yml` also builds for `thumbv7em-none-eabihf` and `wasm32-unknown-unknown`,
builds with the lowest versions of the dependencies, checks what each published package contains,
fuzzes each target for a short time and runs the benchmarks.

## Tests

The tests of each crate compare it with its specification and with other decoders, such as
`hound` for WAV, `aifc` for AIFF, `claxon` for FLAC and `lewton` for Vorbis. A test never compares
the output with an earlier output of the crate itself.

The Rust examples in the README of each crate are compiled and run by `cargo test`. The one in the
repository's README is a copy of the one of `tutti-wav`, and is not tested on its own.

## Fuzzing

[`fuzz`](fuzz/README.md) checks the four promises with random files. CI runs each target for a
short time, and `.github/workflows/fuzz.yml` runs them every day. Fuzz a change of a decoder or an
encoder with `fuzz/run.sh <target>`.

## Benchmarks

[`benchmarks`](benchmarks/README.md) measures the crates and compares them with FFmpeg. A claim
about speed names the command there that shows it.

## Dependencies

The other tutti-audio repositories are git dependencies, pinned by revision in `Cargo.toml`.
`tutti-units` is at the revision that `tutti-buffers` pins, or their types do not match.

The `[dependencies]` blocks in the READMEs name the same revisions. Nothing checks them, so move
them together with the ones in `Cargo.toml`.

## Minimum Rust version

Rust 1.100, the toolchain `rust-toolchain.toml` pins. Raising it is a minor release.

## Releasing

`release-plz` opens a pull request that bumps the versions and changelogs of the crates that
changed, and publishes them once it merges. It runs only when the repository variable
`RELEASE_ENABLED` is set.

crates.io refuses a crate with a git dependency, so `tutti-units` and `tutti-buffers` are published
first.
