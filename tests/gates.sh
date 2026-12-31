#!/usr/bin/env bash
# Source for individual jobs.
if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    if (( $# )); then
        echo "Use tests/oss-gate.sh for individual groups." >&2
        exit 2
    fi
    exec bash "$(dirname "$0")/oss-gate.sh"
fi

GATES=(
    "rust|bash tests/oss-gate.sh rust"
    "concurrency|bash tests/ci-tools.sh"
    "integration|bash tests/oss-gate.sh integration"
)
IMPACTED_RUNS=(rust concurrency integration)
SMOKE_ALWAYS=()
SMOKE_MAPPED=(rust concurrency integration)
SMOKE_COMPILE=(rust concurrency integration)
declare -A CARGO_GATE=([rust]="-" [concurrency]="-" [integration]="-")
declare -A GATE_WEIGHT=([rust]=4 [concurrency]=3 [integration]=3)
declare -A GATE_TIMEOUT=([rust]=1800 [concurrency]=1800 [integration]=1800)
declare -A GATE_PREFLIGHT=(
    [rust]="command -v cargo"
    [integration]="command -v cargo && command -v node && command -v python3 && command -v ssh-keygen"
    [concurrency]="bash tests/ci-tools.sh --preflight"
)
OWN_CHANGE_PATHS=("src/*" "crates/*" "tests/*" "Cargo.toml" "Cargo.lock")
gate_always() { :; }
gate_map() {
    case "$f" in
        specs/*|tear.pins.json|tests/sim.sh|tests/formal.sh|tests/trace.*) add concurrency ;;
        tests/gates.sh|tests/oss-gate.sh|tests/ci-tools.sh) add rust concurrency integration ;;
        tests/*|examples/*|install/*|scripts/*|skills/*|integrations/*) add rust integration ;;
        *) add rust concurrency integration ;;
    esac
}
return 0
