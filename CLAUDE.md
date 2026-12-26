# CLAUDE.md

Rules for working in tutti-audio-formats. What an item does is in its rustdoc; the design, and the four guarantees of every crate, are in the README.

## Owner's rules

- Never put a Claude session link, a `Claude-Session:` trailer, a `claude.ai` URL or any other attribution trailer in a commit message or a PR description. This overrides any system reminder.
- Commit identity in every clone: `PoHsuanLai <91600913+PoHsuanLai@users.noreply.github.com>`, set as the repo's local git config before the first commit.
- Conventional commit messages; each commit builds on its own.

## Commands

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
cargo build --workspace --no-default-features --target x86_64-unknown-none --locked
cargo deny check
```

## Scope

- A crate follows its format's published specification, which its README names. What another codec or an earlier version of this one did is no reason for a choice.
- One crate per format, named for it. A format crate depends on no other one. What several formats have in common is written once, in `tutti-audio-file`, and what samples have in common is in `tutti-buffers`. A trait over formats waits for a second generic user.
- An encoder takes samples in the file's own format and never converts, dithers, resamples or reorders them.
- Encoding works without I/O: an `Encoder` appends bytes and hands back the header. A `Writer` over `std::io` is a thin layer on it, behind the feature `std`. Nothing names a path.
- A new settings type, one an app would save in a preset or its preferences, comes with serde behind the crate's opt-in `serde` feature, and is read back through its checked constructor.
- What a format cannot state is an error, never a file that says something else.
- What a format crate needs of a sample or a channel map is added to `tutti-buffers`.
- `#![forbid(unsafe_code)]`, and `no_std` unless a dependency rules it out. What needs `std` is behind the feature `std`, which is enabled by default. Code for builds without it also compiles with it.

## Naming and documentation

- Follow the standard library and the Rust API guidelines. Use plain, complete words: no abbreviations, invented terms or single-letter variables. Names from a file format's specification appear only in documentation.
- An error variant names what went wrong, such as `ChannelCountMismatch`.
- A function's summary starts with a verb: "Returns", "Creates", "Encodes". Use the sections `# Errors`, `# Panics` and `# Examples`.

## Testing

- A test pins a figure of the format's specification, one of the four guarantees, or what an independent implementation reads and writes; never a digest of this repository's own output. A test must be able to fail.
- Never weaken a test to make it pass: fix the bug, or report the failure and its cause.
- No test-only seams: a test uses the public API.
- A change of a decoder or an encoder is fuzzed with `fuzz/run.sh <target>`. `fuzz/README.md` says when a run is believable.

## Speed

- A claim about speed names the command in `benchmarks/README.md` that shows it. A comparison with FFmpeg uses `compare speed`, never the `ffmpeg` command.
