set -euo pipefail

target=$1
report=$2
progress() {
  [[ -z $report ]] || printf '::akamkd::%s\n' "$*"
}

progress build
printf '\n==> Building AKAMKD\n'
cargo build --target-dir "$target" --release --locked -p akamkd || exit 40
exe=$target/release/akamkd
"$exe" --version >/dev/null || exit 40
progress install
"$exe" install --source "$PWD" --staged || exit 40
