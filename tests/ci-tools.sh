#!/usr/bin/env bash
# Provision missing test tools only in the CI job. The direct, offline gate
# still uses the contributor's PATH. Never install into a shared executable path.
set -euo pipefail
cd "$(dirname "$0")/.."
have_tear() { [[ "$(tear --version 2>/dev/null || :)" == "tear 0.4.0" ]]; }
have_everystate() { [[ "$(everystate --version 2>/dev/null || :)" == "everystate 0.4.4" ]]; }
if [[ ${1-} == --preflight ]]; then
    command -v cargo
    if ! have_everystate; then
        [[ $(uname -sm) == 'Linux x86_64' ]] || { echo 'Install Everystate 0.4.4 on this platform.' >&2; exit 1; }
        for tool in curl sha256sum tar; do command -v "$tool"; done
    fi
    exit 0
fi
[[ $# == 0 ]] || exit 2
tools="$(mktemp -d /tmp/lyot-ci-tools.XXXXXXXX)"
trap 'rm -rf -- "$tools"' EXIT
mkdir -p "$tools/bin"
export PATH="$tools/bin:$PATH"
if ! have_tear; then
    revision=5826b5cf4a0fd8bbbca91c3977c6ddde7ec1e434
    grep -Fq "git+https://github.com/anomalyco/tear?rev=$revision#$revision" Cargo.lock || {
        echo 'The CLI revision no longer matches Cargo.lock.' >&2
        exit 1
    }
    CARGO_TARGET_DIR="$tools/target" cargo install --locked --debug --root "$tools" \
        --git https://github.com/anomalyco/tear --rev "$revision" tear-cli
fi
if ! have_everystate; then
    [[ $(uname -sm) == 'Linux x86_64' ]] || exit 1
    curl --disable --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
        --max-time 90 --retry 2 --output "$tools/es.tgz" \
        https://github.com/mattzcarey/everystate/releases/download/v0.4.4/everystate-linux-x64.tar.gz
    printf '%s  %s\n' ab35d68842a6a3886d3885227080ecd54101d225e561c01891c6e4b2d6ba5fa0 "$tools/es.tgz" | sha256sum --check
    tar -xOzf "$tools/es.tgz" everystate >"$tools/bin/everystate"
    chmod 700 "$tools/bin/everystate"
fi
tear --version
everystate --version
have_tear && have_everystate || exit 1
bash tests/oss-gate.sh concurrency
