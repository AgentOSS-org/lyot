#!/usr/bin/env bash
# Mutation testing: change the code a little and see whether a test notices.
#
#   tests/mutants.sh PART [cargo-mutants options]
#
# PART is select, schema, profiles, team or tokens: the code where a quiet
# mistake hurts most. PART proofs is the functions that proofs/ covers.
#
# Each mutant is judged by `cargo test`, then by the Python suites that
# cover that part, one after the other, and last by the small-range tests in
# proofs/. A mutant counts as missed only if all of them pass. With
# LYOT_MUTANTS_SUITES=all every Python suite runs, which is about three times
# slower for each missed mutant. The run works on a copy, so this checkout
# does not change. Results go to target/mutation/PART, or under
# LYOT_MUTANTS_OUT. Settings are in .cargo/mutants.toml.
#
# Needs python3 and cargo-mutants 27.1.0 (cargo install --locked
# cargo-mutants@27.1.0). A caught mutant takes a few seconds and a missed one
# a minute or more. With the default two jobs a part takes 15 to 60 minutes
# on an idle computer. Set LYOT_MUTANTS_JOBS for more jobs. After adding
# tests, add --iterate to try only the mutants that the last run of this part
# missed.
set -euo pipefail
cd "$(dirname "$0")/.."

all=(split migration matching connection catalog usage usage_recovery acceptance fidelity schema dx
    terminal team_policy team_sync watch update)
case "${1-}" in
    select)
        files=(src/engine/select.rs src/engine/rows.rs)
        first=(matching fidelity acceptance dx schema) ;;
    schema)
        files=(src/engine/contract.rs src/engine/schema.rs src/schema.rs)
        first=(fidelity acceptance schema dx) ;;
    profiles)
        files=(src/engine/profile.rs src/profiles.rs src/store/profiles.rs)
        first=(matching migration split fidelity acceptance catalog dx) ;;
    team)
        files=(src/team.rs 'src/team/*.rs' src/store/guards.rs src/store/team.rs
            src/store/enrollment.rs src/store/files/accounts.rs)
        first=(migration connection dx catalog usage team_policy team_sync) ;;
    tokens)
        files=(src/engine.rs)
        first=(fidelity acceptance usage dx) ;;
    proofs)
        # Only the functions that proofs/ covers. See proofs/build.rs.
        files=(src/update.rs src/usage.rs src/terminal.rs src/engine/guide.rs src/main.rs src/store.rs
            src/engine/select.rs src/engine/schema.rs)
        only='(replace| in) (Number::read|rank|share|reduction|bar|commas|distance|valid_name|label|descend)( ->|$)'
        first=(acceptance dx usage terminal update) ;;
    *)
        echo "Usage: tests/mutants.sh select|schema|profiles|team|tokens|proofs [cargo-mutants options]" >&2
        exit 2 ;;
esac
suites="${first[*]}"
if [[ "${LYOT_MUTANTS_SUITES:-part}" = all ]]; then
    for name in "${all[@]}"; do
        [[ " $suites " = *" $name "* ]] || suites+=" $name"
    done
fi
suites="${suites// /,}"
# The proof crate tries its properties on small ranges of the same source.
[[ ! -f proofs/Cargo.toml ]] || suites+=",proofs"
part="$1"
shift

target="${CARGO_TARGET_DIR:-$PWD/target}"
[[ "$target" = /* ]] || target="$PWD/$target"
out="${LYOT_MUTANTS_OUT:-$target/mutation}/$part"
mkdir -p "$out"

# Tests run built programs and need private homes, so neither the copy nor
# the temporary folder may be writable by others.
scratch="$(mktemp -d "${TMPDIR:-/tmp}/lyot-mutants.XXXXXXXX")"
trap 'rm -rf -- "$scratch"' EXIT
mkdir -m 700 "$scratch/tree" "$scratch/tmp"
git ls-files -coz --exclude-standard |
    tar --null --ignore-failed-read -T - -cf - | tar -xf - -C "$scratch/tree"
cp tests/mutants/suites.rs "$scratch/tree/tests/mutant_suites.rs"

# Each job builds in its own copy, away from a shared target folder.
unset CARGO_TARGET_DIR
code=0
LYOT_MUTANT_SUITES="$suites" TMPDIR="$scratch/tmp" cargo mutants --dir "$scratch/tree" --output "$out" \
    --jobs "${LYOT_MUTANTS_JOBS:-2}" --no-times --colors never \
    "${files[@]/#/--file=}" ${only:+--re "$only"} "$@" || code=$?

python3 -IB tests/mutants/score.py "$out/mutants.out"
exit "$code"
