#!/usr/bin/env bash
# Fuzz every entry point that reads input Lyot does not control.
#
#   fuzz/run.sh [SECONDS_PER_TARGET] [TARGET...]
#
# Needs cargo-fuzz 0.13 and a nightly toolchain. Set FUZZ_CARGO if nightly is
# not reached with "cargo +nightly", and FUZZ_JOBS to run more or fewer than
# four targets at once. Each target stops at 2 GiB of memory or after 10
# seconds on one input, and both count as failures. See README.md.
set -euo pipefail
cd "$(dirname "$0")"
seconds="${1:-60}"
shift || true
targets=("$@")
if (( ${#targets[@]} == 0 )); then
    targets=(document select profile schema costs text)
fi
read -ra cargo <<< "${FUZZ_CARGO:-cargo +nightly}"
jobs="${FUZZ_JOBS:-4}"
mkdir -p logs

length() {
    case "$1" in
        text) echo 256 ;;
        profile) echo 2048 ;;
        costs) echo 8192 ;;
        *) echo 4096 ;;
    esac
}

# Seeds that suit a target, besides its own.
shared() {
    case "$1" in
        document | costs) echo seeds/samples seeds/document seeds/costs ;;
        text) echo seeds/samples seeds/document ;;
    esac
}

"${cargo[@]}" fuzz build

run() {
    local target="$1"
    mkdir -p "corpus/$target"
    # shellcheck disable=SC2046
    "${cargo[@]}" fuzz run "$target" "corpus/$target" "seeds/$target" $(shared "$target") -- \
        -max_total_time="$seconds" -max_len="$(length "$target")" -timeout=10 \
        -rss_limit_mb=2048 -dict=json.dict -print_final_stats=1 \
        > "logs/$target.log" 2>&1
}

failed=0
pids=()
for target in "${targets[@]}"; do
    while (( $(jobs -rp | wc -l) >= jobs )); do
        wait -n || true
    done
    run "$target" &
    pids+=("$!")
done
for i in "${!targets[@]}"; do
    target="${targets[$i]}"
    if wait "${pids[$i]}"; then
        result=ok
    else
        result=FAILED
        failed=1
    fi
    count="$(sed -n 's/^stat::number_of_executed_units: //p' "logs/$target.log")"
    echo "$target: $result, ${count:-no} inputs in ${seconds}s (logs/$target.log)"
done
if (( failed )); then
    echo "A failing input is in fuzz/artifacts/TARGET/. Replay it with:" >&2
    echo "  cargo +nightly fuzz run TARGET fuzz/artifacts/TARGET/FILE" >&2
fi
exit "$failed"
