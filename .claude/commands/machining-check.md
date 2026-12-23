---
description: "Use to check a change to the Machining workspace: the fork's light checks, one app run with pictures, and the time each took. Also tidies old build files when the disk is filling up."
argument-hint: "[quick | tidy]"
---
Check the Machining workspace. Asked for: $ARGUMENTS

1. Run `scripts/machining/check.sh` in the background (5 to 8 minutes) and wait for its summary.
   - `quick`: only `tests lint lists`, and no app run. If a toolpath, the post or the simulation
     changed since the last full check, do the full check anyway and say so.
   - Leave out `engine` only when neither `feature-machining` nor `engine-machining` changed.
2. Run the app once: `python3 scripts/machining/drive.py <scratch folder>`, then look at the
   pictures. To see the change itself, write its steps in a file and pass that as well; the top of
   the script shows how. It uses a tool library of its own, never the user's.
3. If something fails, find the cause and fix it, then run that step again. Never skip or weaken a
   test to get it passing.
4. `tidy`, or less than 15 GB free: run `python3 scripts/machining/tidy-build.py`, say what would go,
   then run it with `--go`. The person asking for `tidy` is their yes; otherwise ask first.

Never run `cargo clean`, `cargo xtask ci`, the wasm build or a whole ui-egui or engine test suite.

Reply with a short table: each check, its result and its time. Then what you saw in the app, and
anything not checked.
