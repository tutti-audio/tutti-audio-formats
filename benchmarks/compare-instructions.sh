#!/usr/bin/env bash
# Compares the number of instructions with another commit: `benchmarks/compare-instructions.sh <commit>`.
#
# Fails if a number grows by more than 1%. Run it after committing: it measures the working tree and
# a checkout of the commit.
set -euo pipefail
cd "$(dirname "$0")/.."

base=${1:?"usage: benchmarks/compare-instructions.sh <commit>"}
export GUNGRAUN_HOME=${GUNGRAUN_HOME:-$PWD/target/gungraun}

# Without this, a wrong name would look like a commit without benchmarks.
git rev-parse --quiet --verify "$base^{commit}" >/dev/null || { echo "not a commit: $base"; exit 1; }
if ! git cat-file -e "$base:benchmarks/benches/instructions.rs" 2>/dev/null; then
    echo "$base has no benchmarks"
    exit 0
fi
directory=$(mktemp -d)
trap 'git worktree remove --force "$directory"' EXIT
git worktree add --quiet --detach "$directory" "$base"
# The same benchmarks with the crates of the base, so that only the crates differ.
rm -r "$directory/benchmarks"
cp -r benchmarks "$directory/benchmarks"
rm -rf "$directory/benchmarks/target"

(cd "$directory/benchmarks" && cargo bench --bench instructions -- --save-baseline=base)
cd benchmarks
log=$(mktemp)
trap 'rm -f "$log"; git worktree remove --force "$directory"' EXIT
cargo bench --bench instructions -- --baseline=base --callgrind-limits='ir=1%' | tee "$log"
# Without the numbers of the base there is nothing to compare, which is not an error for Gungraun.
if ! grep -q 'Instructions:' "$log" || grep 'Instructions:.*N/A' "$log"; then
    echo "the numbers of $base are missing"
    exit 1
fi
