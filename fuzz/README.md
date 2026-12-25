# Fuzzing

```bash
cargo install cargo-fuzz
fuzz/run.sh mp3_decode 60
```

libFuzzer changes files at random and keeps the ones that reach new code. The targets check more than that nothing panics:

| Targets | Checks |
|---|---|
| `flac_decode`, `vorbis_decode`, `mp3_decode` | The size of the blocks and failures of the reader do not change the samples or the error. The number of frames is the stated one. An error is returned again. After seeking, the samples are the ones of the whole file. FLAC samples are also the ones of `claxon`. Encoding the ID3 tag of an MP3 file again keeps its frames. |
| `wav_decode`, `aiff_decode` | A part has the samples of the whole file. Encoding the samples again keeps them. The base note and the loops of an instrument are valid. |
| `wav_round_trip`, `aiff_round_trip`, `flac_round_trip` | Encoding returns an error or keeps the signal. The size of the blocks does not change the file. |
| `vorbis_round_trip`, `mp3_round_trip` | Encoding returns an error or a valid file with the same number of frames, and the errors are not louder than the signal. The size of the blocks does not change the file. |

All of them also check that an input takes less than 10 seconds and 1 GiB.

- **Checksums:** almost every change of a FLAC or Ogg file makes a checksum wrong, which would hide the rest of the decoder. The targets therefore also decode the file with correct checksums.
- **First inputs:** the files of the tests, and `corpus/*/seed-*`. Without a real file, a fuzzer does not get past the header. Add one for each new feature of a format.
- **Dictionaries:** names such as `APETAGEX`, which are rarely found at random.

## An input that fails

It is in `artifacts/<target>`, and the output has the command to run it again. Fix the cause, and add a test with a small file that shows it to the crate.

## Is a run believable?

A run without a failure only means something if the fuzzer could have found one. Check two things after changing a target:

- `cov:` in the output, the number of places in the code that were reached. It should grow in the first seconds.
- Whether it finds a bug that you add to the decoder, such as a wrong position after seeking. First run the target without the bug: a failure that was there before proves nothing.

A decoder that returns the same wrong samples every time passes for MP3 and Vorbis. The tests of the crates compare those with other decoders.
