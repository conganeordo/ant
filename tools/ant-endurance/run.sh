#!/usr/bin/env bash
set -euo pipefail
dir=$(cd -- "$(dirname -- "$0")" && pwd)
root=$(cd -- "$dir/../.." && pwd)
usage() {
  echo "Usage: bash tools/ant-endurance/run.sh smoke|endurance /path/to/new-result.jsonl" >&2
  exit 2
}
[[ $# == 2 ]] || usage
case "$1" in
  smoke) args=(--cases closed:8,pipeline:8 --warmup 3 --seconds 10) ;;
  endurance) args=(--cases closed:64,pipeline:64 --warmup 20 --seconds 180) ;;
  *) usage ;;
esac
[[ -r /proc/self/status ]] || { echo 'This lab runner requires Linux /proc.' >&2; exit 2; }
output=$(realpath -m -- "$2")
[[ ! -e "$output" ]] || { echo 'Refusing to replace existing output.' >&2; exit 2; }
mkdir -p -- "$(dirname -- "$output")"
lab=$(mktemp -d "${TMPDIR:-/tmp}/ant-endurance-ci.XXXXXX")
trap 'rm -rf -- "$lab"' EXIT
mkdir -p "$lab/lab/input/ant/rust"
cp -R -- "$root/rust/Cargo.toml" "$root/rust/Cargo.lock" "$root/rust/src" "$root/rust/examples" "$lab/lab/input/ant/rust/"
cp -- "$dir/bench.rs" "$lab/lab/input/ant/rust/examples/bench.rs"
(
  cd -- "$lab"
  python3 -B "$dir/bench-meter.py"
  # Build the meter in the scratch copy, leaving the actual repository unchanged.
  export CARGO_TARGET_DIR="$lab/target"
  cargo build --locked --manifest-path lab/input/ant/rust/Cargo.toml --features stability-lab --example bench
  python3 -B "$dir/endurance.py" "$lab/target/debug/examples/bench" "${args[@]}" --output "$output"
)
