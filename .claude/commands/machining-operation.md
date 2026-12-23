---
description: "Use to add a new kind of operation to the Machining workspace, in full: settings, toolpath, tests, command, ribbon button, dialog, picture, simulation and post."
argument-hint: "<operation name> [what it should do]"
---
Add this operation: $ARGUMENTS

Work out what it does from public documentation and general machining practice. Never copy another
program's text, icons or code. If what it should cut is unclear, ask one question before starting.

Read `docs/machining-notes.md`, then the nearest operation already there. Its places, in order:

1. **Settings**: `crates/feature-machining/src/operation/more.rs` (2D) or `operation/surfacing.rs`
   (3D: a new `Strategy`), and its id in `KIND_IDS` in `operation.rs`. Every number has limits and a
   default. Raise `FORMAT` in `project.rs`, as older builds can't read a project that has it.
2. **Toolpath**: a file in `crates/feature-machining/src/toolpath/` (2D) or in `toolpath/surfacing/`
   (3D). A move stays down between cuts only where the way is known to be clear.
3. **Tests**, beside it: it cuts where it should; it never goes into the part; depths stay within
   the flutes; hostile numbers are refused; the simulation finds no gouge.
4. **Command**: `crates/engine-machining/src/lib.rs` and `ops.rs`, what it reads from the design in
   `geometry.rs`, and a case in `crates/engine-machining/tests/`.
5. **Ribbon**: `crates/ui-egui/src/workspace.rs`; `OPENS_CARD` in `machining/mod.rs`; the list in
   `machining/tests.rs`; `command_help.rs`. Use an icon the app already has.
6. **Dialog**: `kind_label` and `need` in `machining/dialogs/operation.rs`, its fields in `kinds.rs`.
7. **Picture**: `machining/figures.rs` (2D) or `solid_figures.rs` (3D), our own drawing.
8. **Words**: `cmd.machining.<id>` and `help.machining.<id>` in
   `assets/locales/pending/machining.json`, sorted, English only.

Then check it as `.claude/commands/machining-check.md` says, in full, with an app run that adds the
operation, opens each tab of its dialog, hovers over its button and simulates it. Update the notes
and the history, commit, and push to `arlen` without force.

Reply with what it does, its settings, what it won't cut, and the check table. Say plainly that no
real cut has been made.
