#!/usr/bin/env bash
# Fuzzes a target for a number of seconds: `fuzz/run.sh <target> [seconds]`.
#
# The inputs that it finds stay in `fuzz/corpus/<target>`, so that the next run continues with them.
# An input that fails is written to `fuzz/artifacts/<target>`, and the last lines show how to run it
# again. Needs `cargo install cargo-fuzz`.
set -euo pipefail
# The toolchain file of this directory selects the nightly toolchain.
cd "$(dirname "$0")"

target=${1:?"usage: fuzz/run.sh <target> [seconds]"}
seconds=${2:-60}

corpus=corpus/$target
mkdir -p "$corpus"
options=(-max_total_time="$seconds" -timeout=10 -rss_limit_mb=1024 -print_final_stats=1)
if [[ $target == *_decode ]]; then
    # The files of the tests are the first inputs.
    data=../crates/tutti-${target%_decode}/tests/data
    if [[ -d $data ]]; then
        find "$data" -type f ! -name '*.f32' -exec cp -n {} "$corpus/" \;
    fi
    options+=(-dict="dictionaries/$target.dict" -max_len=65536)
else
    options+=(-max_len=8192)
fi

# No crate has unsafe code, so the address sanitizer would only make the runs slower.
# The default target is the one that cargo-fuzz was built for, which can be another one.
host=$(cargo -vV | sed -n 's/^host: //p')
cargo fuzz run --fuzz-dir . --target "$host" --sanitizer none "$target" "$corpus" -- "${options[@]}"
