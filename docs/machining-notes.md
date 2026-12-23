# Machining notes (fork-only, `arlen` branch)

A CAM workspace (2D and 3-axis 3D) for a 6040 router on GRBL 1.1f. This is the short guide to how it
is now. The reasons and details behind each part are in [machining-history.md](machining-history.md):
search it for the bold heading, don't read it through.

## Pull and rebuild (on the PC)
Double-click `arlen-pull-and-run.cmd` in `C:\Dev\solidcraft`. By hand:
```powershell
git pull origin arlen
```
```powershell
cargo run --release -p solidcraft
```

## Where things live
- `crates/feature-machining/src/`: the project and toolpath maths, plain values only.
  - `project.rs`, `setup.rs`, `array.rs`: what is saved. `tools.rs`: the tool library.
  - `operation.rs`, `operation/more.rs` (the later 2D kinds), `operation/surfacing.rs` (3D): settings.
  - `toolpath.rs`: moves, depth passes, joining rings. One file per 2D kind in `toolpath/`
    (`contour`, `pocket`, `drill`, `facing`, `slot`, `round`, `edges`, `engrave`).
  - `toolpath/adaptive.rs`: the plan; `adaptive/{grid,walks}.rs`: its grid and its walks.
  - `toolpath/surfacing.rs`: the 3D plan and joining passes; `surfacing/levels.rs` (level layers),
    `patterns.rs` (lines laid over the body), `rings.rs` (even distance), `corners.rs`.
  - `surface.rs`: the cutter dropped on the body's triangles. `profile.rs`: outlines.
  - `post.rs`: GRBL. `sim.rs`, `sim/shape.rs`: the simulation.
- `crates/engine-machining/src/`: the `machining.*` commands. `lib.rs` (their list), `ops.rs`,
  `geometry.rs` (exact outlines of picked faces), `surfacing.rs` (reads the body, keeps paths),
  `post.rs`, `simulate.rs`, `store.rs` (the project file), `tools.rs`.
- `crates/ui-egui/src/machining/`: the screen.
  - `mod.rs`: state, entering and leaving, running commands. `card.rs`: the card. `stock.rs`: its
    Stock page. `texts.rs`: its words. `paths.rs`: toolpaths and the overlay in the view.
  - `dialogs.rs`, `dialogs/{setup,operation}.rs`; `form.rs` (Setup tabs), `kinds.rs` (fields only
    some kinds have), `numeric.rs` (number fields).
  - `browser.rs`, `body.rs`, `copies.rs`, `sim.rs`, `tools.rs`; pictures in `figures.rs` and
    `solid_figures.rs`.
- `assets/locales/pending/machining.json`: every string, English only.
- Tests: `tests.rs` beside the file they test; engine tests in `crates/engine-machining/tests/`.
- Upstream files touched, a few lines each: `Cargo.toml`, `crates/engine-app`,
  `crates/engine/src/cmd/mod.rs`, `xtask/src/layers.rs`, and in `crates/ui-egui/src/`: `lib.rs`,
  `workspace.rs`, `command_help.rs`, `context_menu.rs`, `toolbar.rs`, `browser.rs`, `viewport.rs`,
  `i18n.rs`, `render_workspace_ribbon.rs`.

## Rules that must keep holding
**The design**
- Machining never changes the design, its file or its undo. The project is
  `<design>.machining.json` beside it, written after every change once the design has a file.
- The project file is format 12. Older formats load; a newer or unreadable one is refused and never
  overwritten. A new saved setting needs a default, and a new format when older builds can't read it.
- The tool library is per user (`%LOCALAPPDATA%\SolidCraft\Machining\tools.json`, format 3). An
  operation keeps its own copy of its tool. Sizes are kept in mm whatever units show.
- Everything goes through a command; the UI sends nothing until OK, or a finished edit.

**Cutting**
- Z is always the design's Z. Toolpaths and the simulation stay in design coordinates; only the post
  moves to the work zero and turns the axes.
- 2D cuts follow exact outlines; 3D cuts rest the cutter on the body's triangles (0.005 mm), so no
  strategy can cut into the body. Picked faces only bound where 3D passes run.
- A move between cuts stays down only where the way is known to be clear; otherwise it lifts.
- No pass is deeper than the tool's flutes. A cut that can't be made says why.
- Several faces are cut each to its own height, highest first (`toolpath::in_turn`).

**The post**
- `G21 G90 G17 G94`, the setup's G54 to G59, arcs as `G2`/`G3`. No `M6`, `T` or canned cycles.
- Rapids never go sideways and down together. Tool changes and the end park at machine zero
  (`G53`, Z first), so the machine must be homed; a change pauses with `M0`.
- An array is cut one operation on every part at a time.

**The simulation**
- It replays exactly the moves posted. It reports rapids into stock, shank rubs and gouges (over
  0.05 mm into the design). Stock left shows amber at the end only.
- Trace, Engrave and a sharp edge's Chamfer cut below the design on purpose, so are not gouges.

**The screen**
- One body for each setup, shown alone while it is worked on.
- Every number goes through `numeric::length` or `numeric::number`: it counts once, on leaving.
- The design's right-click menus stay shut in this workspace.
- Names, pictures and wording are our own; nothing is copied from another CAM program.

## Adding an operation
1. Its settings in `operation/`, its id in `KIND_IDS`, its maths in `toolpath/` with tests.
2. Its command in `engine-machining/src/lib.rs`, and what it reads from the design in `geometry.rs`.
3. The ribbon in `workspace.rs`, `OPENS_CARD` in `machining/mod.rs`, and the ids in its `tests.rs`.
4. Its fields in `kinds.rs`, its picture, its icon, and its strings.

## Not done
- Round stock, turning, tilted or flipped setups.
- Linking has no settings; the simulation doesn't show the thread itself.
- No real cut has been reported yet: do an air cut first.

## Build notes
- Never run `cargo clean`, `cargo xtask ci`, the wasm build or whole test suites. Check only the
  crates changed, and always run the `feature-machining` tests.
- Keep one set of build flags: a change of flags rebuilds about 1,300 crates (57 min once).
- `target/debug` collects old copies of every crate (44 GB once). `cargo build
  --message-format=json` lists the files in use; the rest, and `incremental`, can go.
- To see the app in the cloud: run `target/debug/solidcraft --sample --control PORT` under
  `Xvfb :99` (needs `libxkbcommon-x11-0`); drive it with `ui.handles`, `ui.click`, `ui.screenshot`.
- When the app looks wrong on the PC, ask for `git log -1 --oneline` first: it once ran an old commit.
- "Failed to remove file" on Windows: a SolidCraft window is still running.
