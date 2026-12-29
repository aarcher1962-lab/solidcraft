#!/usr/bin/env bash
# Runs rustc for cargo (RUSTC_WRAPPER, set by check.sh), the crates that need many GB one at a time:
# two of them together run this machine out of memory.
for arg in "$@"; do
    case $arg in
        solidcraft_engine | solidcraft_ui_egui | solidcraft_gpu | solidcore_kernel | solidcore_ops)
            exec flock "${TMPDIR:-/tmp}/machining-heavy.lock" "$@"
            ;;
    esac
done
exec "$@"
