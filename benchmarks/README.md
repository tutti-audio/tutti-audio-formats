# Benchmarks

Three tools, each for a different question. This directory is its own workspace, so that the crates do not depend on them.

## Did a change make the code slower?

```bash
cargo bench --bench instructions
benchmarks/compare-instructions.sh origin/main
```

Valgrind counts the instructions. The counts differ by less than 0.2% between runs, also on a busy computer, so CI compares each pull request with its base and fails if a count grows by more than 1%. If a change is worth its cost, say so in the pull request: the job stays red. The benchmarks of the pull request also run with the crates of the base, so the job fails too if they need a changed API. Instructions are not time: confirm an improvement with the next tool. This needs Valgrind and `cargo install gungraun-runner --version 0.20.2`.

## How long does it take?

```bash
cargo bench --bench time
```

Criterion measures the time to open, decode, seek and encode. Compare results only from the same computer.

## How does it compare with FFmpeg?

```bash
cargo run --release --features ffmpeg --bin compare -- speed music.mp3 music.flac
cargo run --release --features ffmpeg --bin compare -- samples music.mp3 music.flac
```

`speed` runs both decoders in the same process, on one thread, with the file in memory. They take turns, and the result is the median ratio of the processor time with a confidence interval of 95%. This decoder is also compared with itself. If that control is not within 2% of 1, the result is marked as not reliable. Both check the checksums of FLAC. FFmpeg does not interleave its samples, which is a small advantage for it. It also reads the start of the file while opening it, so use files of at least a minute.

`samples` compares the decoded samples. Those of FLAC, WAV and AIFF have to be equal, and those of MP3 and Vorbis can differ by half a step of 16 bits.

FFmpeg returns another number of frames for some short Vorbis files, whose last page is also the first one with audio. The number of frames that the file states is the correct one.

Both need the development files of FFmpeg (`libavformat-dev` on Debian and Ubuntu, `ffmpeg-devel` on Fedora).

Do not measure the `ffmpeg` command instead. It uses several threads and spends more time on other work than on decoding.

## Reporting a result

State the processor, the version of FFmpeg, the files, and the ratio with its interval.
