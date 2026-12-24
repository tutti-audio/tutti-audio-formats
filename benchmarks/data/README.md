# Benchmark files

Three or ten seconds of the signal in `src/signal.rs`, so that the files have no copyright of others. They were created with FLAC 1.5.0, LAME 3.100 and the libvorbis 1.3.7 of FFmpeg 8.1.3, from the directory `benchmarks`:

```bash
cargo run --release --bin signal > signal.wav
flac --no-padding --until=132300 -o data/music.flac signal.wav
lame -b 192 signal.wav data/music.mp3
ffmpeg -i signal.wav -map_metadata -1 -fflags +bitexact -flags:a +bitexact -c:a libvorbis -q:a 5 data/music.ogg
```

New files change all results, so keep these unless there is a reason.
