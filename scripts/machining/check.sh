#!/usr/bin/env bash
# The Machining fork's light checks, one after another, with the time each took.
#
#   scripts/machining/check.sh                 all of them: tests lint engine lists build
#   scripts/machining/check.sh tests lint      only those named
#
#   tests   the feature-machining tests (where the cutter goes): never leave these out
#   lint    clippy on the three Machining crates
#   engine  the engine-machining tests, against real bodies
#   lists   cargo xtask lists (sorted strings and lists)
#   build   the app, as target/debug/solidcraft
#   used    lists the build files all of the above use, for tidy-build.py
#
# Everything takes 5 to 8 minutes, so run it in the background and read the summary. The flags stay
# as they are on purpose: a change of flags builds about 1,300 crates again.
set -u
cd "$(dirname "$0")/../.." || exit 1
logs=${MACHINING_LOGS:-${TMPDIR:-/tmp}/machining}
mkdir -p "$logs"
export CARGO_INCREMENTAL=0
export RUSTC_WRAPPER=$PWD/scripts/machining/one-heavy.sh
slim=(--config profile.dev.debug=false --config profile.dev.codegen-units=256)
ui=(--config profile.dev.package.solidcraft-ui-egui.opt-level=0)
crates=(-p solidcraft-feature-machining -p solidcraft-engine-machining -p solidcraft-ui-egui)
failed=0

json=--message-format=json

run_step() {
    case $1 in
        used)
            cargo test -p solidcraft-feature-machining --lib --no-run $json &&
                CARGO_BUILD_JOBS=2 cargo clippy "${crates[@]}" --lib $json "${slim[@]}" "${ui[@]}" -- -D warnings &&
                cargo test -p solidcraft-engine-machining --no-run $json "${slim[@]}" &&
                cargo build -p xtask $json &&
                CARGO_BUILD_JOBS=2 cargo build -p solidcraft $json "${slim[@]}" "${ui[@]}"
            ;;
        tests) cargo test -p solidcraft-feature-machining --lib ;;
        lint) CARGO_BUILD_JOBS=2 cargo clippy "${crates[@]}" --lib "${slim[@]}" "${ui[@]}" -- -D warnings ;;
        engine) CARGO_BUILD_JOBS=2 cargo test -p solidcraft-engine-machining --no-fail-fast "${slim[@]}" ;;
        lists) cargo xtask lists ;;
        build) CARGO_BUILD_JOBS=2 cargo build -p solidcraft "${slim[@]}" "${ui[@]}" ;;
    esac
}

[ $# -gt 0 ] || set -- tests lint engine lists build
for step in "$@"; do
    case $step in tests | lint | engine | lists | build | used) ;; *)
        echo "unknown step: $step (tests, lint, engine, lists, build)" >&2
        exit 2
        ;;
    esac
done
for step in "$@"; do
    start=$SECONDS
    if run_step "$step" >"$logs/$step.log" 2>&1; then result=ok; else result=FAILED failed=1; fi
    took=$((SECONDS - start))
    passed=$(awk '/^test result:/ {n += $4} END {if (n) print n " passed"}' "$logs/$step.log")
    printf '%-7s %-6s %dm %02ds  %s\n' "$step" "$result" $((took / 60)) $((took % 60)) "$passed"
    [ $result = ok ] || grep -E -A6 '^error|panicked at|^test .* FAILED|xtask:' "$logs/$step.log" | head -40
done
echo "logs: $logs"
exit $failed
