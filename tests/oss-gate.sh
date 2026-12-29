#!/usr/bin/env bash
# Run the complete offline-capable suite directly, or a single group.
set -euo pipefail
cd "$(dirname "$0")/.."
# A runner may put TMPDIR on a noexec mount or under a group-writable
# directory. Tests run installed binaries and require private Lyot homes.
scratch="$(mktemp -d /tmp/lyot-gate.XXXXXXXX)"
trap 'rm -rf -- "$scratch"' EXIT
export TMPDIR="$scratch"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" PYTHONDONTWRITEBYTECODE=1
target="${CARGO_TARGET_DIR:-$PWD/target}"
[[ "$target" = /* ]] || target="$PWD/$target"
bin="$target/release/lyot"
build() {
    cargo build --locked --release --bins -p lyot -p lyot-site
}

web_checks() {
    npm --prefix web ci --ignore-scripts --no-audit --no-fund
    npm --prefix web run lint
    npm --prefix web run build
}

rust_checks() {
    cargo fmt --all --check
    cargo clippy --workspace --locked --release --all-targets -- -D warnings
    cargo test --workspace --release --locked
}

concurrency_checks() {
    tests/formal.sh "$bin"
    tests/sim.sh "$bin"
}

integration_checks() {
    python3 -IB tests/origin.py "$bin-site"
    for suite in split migration matching connection catalog usage usage_recovery acceptance fidelity schema; do
        python3 "tests/$suite.py" "$bin"
    done
    node tests/agent.mjs "$bin"
    node examples/agent_demo.mjs "$bin"
    python3 -IB examples/schema_demo.py "$bin"
    python3 tests/dx.py "$bin"
    python3 -IB tests/terminal.py "$bin"
    python3 -IB tests/installer.py
    tests/install-lifecycle.sh
    python3 -IB tests/installer_network.py
    python3 -IB tests/install-moment.py --bins "$target/release"
    python3 -IB tests/hello.py "$bin"
    python3 -IB tests/update.py "$bin"
    python3 tests/deploy.py "$bin-server"
    python3 examples/team.py "$bin"
    python3 -IB examples/tour.py --check "$bin"
    python3 tests/team_policy.py "$bin"
    python3 tests/team_sync.py "$bin"
    python3 tests/watch.py "$bin"
    python3 tests/team_abuse.py "$bin"
    python3 tests/sim_many.py "$bin"
    # Kills the programs at every write. Without strace on Linux only its file damage tests run.
    python3 tests/sim_crash.py "$bin"
}

browser_checks() {
    (cd web
        node tests/origin.mjs "$bin-site"
        node tests/signin.mjs "$bin"
        node tests/browser.mjs "$bin"
        node tests/site.mjs "$bin"
        node tests/evidence.mjs "$bin"
    )
    python3 tests/team_browser.py "$bin"
}

if (( $# > 1 )); then echo "Expected at most one check group." >&2; exit 2; fi
case "${1-all}" in
    all) web_checks; rust_checks; build; concurrency_checks; integration_checks; browser_checks ;;
    web) web_checks ;;
    rust) rust_checks ;;
    concurrency) build; concurrency_checks ;;
    integration) build; integration_checks ;;
    browser) web_checks; build; browser_checks ;;
    *) echo "Choose all, web, rust, concurrency, integration or browser." >&2; exit 2 ;;
esac
