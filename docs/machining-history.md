# Machining history (fork-only, `arlen` branch)

Every decision with its reason, in the order it was made. Start with the short guide,
[machining-notes.md](machining-notes.md); look here when you need to know why. Some entries were
changed by later ones, and paths are as they were at the time.

## Decisions
- **Machining is its own workspace**, in the Workspace switcher after Design, Drawing and Render (`workspace::enter(app, "machining")`, `machining::active`).
  - It runs on the design's model, like Design: entering goes to Design first, then swaps the ribbon for Machining's one tab and opens the card. Leaving brings back the design tab that was showing and closes the card.
  - The Machining tab is no longer in the Design ribbon; any Machining command started elsewhere (the search, a shortcut) switches to the workspace first, so there is one way in.
  - It is a built-in-style workspace, not a plugin workspace: no layout switch, just a flag on `app.machining` that `visible_tabs`, the switcher and the app bar read. Render, Drawing or a plugin workspace win over the flag, and entering any of them clears it.
  - Ribbon: Setup | Tool Library | 2D | 3D | Actions (Simulate, Post). The switcher icon reuses `extrude_cut`, so no new icon or attribution row.
  - The 2D buttons are commands too (`machining.contour`, `.pocket`, `.adaptive`, `.drill`): `machining.operation.add` with the kind fixed and the setup (default the last) and tool (default the library's first) optional. From the ribbon they use the card's setup and tool, and add a setup when there is none.
- **Dialogs, OK and Cancel** (`crates/ui-egui/src/machining/dialogs.rs`): nothing is sent until OK; Cancel, Esc or the close button drop the copy.
  - The Machining card is the project's browser: setups (New Setup, Edit Setup, Remove Setup) and the chosen setup's operations (Edit Operation, Remove Operation), the toolpath summary, Post for GRBL and Simulation.
  - **Setup dialog** (modal; tabs Setup, Stock and Post Process, see bite 14's entry). A new setup starts as the model's bounding box. The viewport shows the stock box and zero it would make while it is open. A new setup is `machining.setup.add` then `machining.setup.edit` with everything; if the edit is refused the new setup is removed again. The ribbon's Setup opens it on a new setup.
  - **Operation dialog** (not modal, so faces can be picked in the design while it is open): opened by the ribbon's 2D buttons on the card's chosen setup, or by Edit Operation. Tabs: Tool (the cutter, its sizes and feeds), Geometry (the faces, holes or edges, cut side, holding tabs), Heights (clearance, bottom offset), Passes (direction, stock to leave, stepdown, peck, load), Linking (how the cutter moves between cuts; no settings of its own yet). A new operation starts with the faces picked in the design; OK stays off until it has a face, hole or edge and a tool. OK sends one `machining.operation.add` or `machining.operation.edit` with every setting.
  - An operation asked for before any setup opens the Setup dialog first; its OK then opens the operation.
- **Browser rows** (`machining/browser.rs`): in the Machining workspace only, a "Machining" heading at the bottom of the Browser, each setup under it and each setup's operations under the setup, numbered in run order. They read the engine's project (kept per design and in the sidecar), so leaving the workspace hides them and coming back shows them unchanged.
  - Dragging an operation row up or down its setup changes the run order, as in the card's list; Escape while dragging leaves it. Operations stay in their setup.
  - Setup menu: Edit this setup, New Operation (the Operation dialog, starting on the last operation type chosen), Simulate this setup, Delete this setup (a warning with Delete and Cancel; Cancel is the default, so Enter cancels).
  - Operation menu: Edit Operation, Show/Hide Toolpath, Delete Operation.
  - Each operation has an eye, like a body's: open draws its toolpath, closed doesn't. Every open one is drawn, in every setup, for as long as the workspace shows (also with the card closed); a simulation shows the cut stock instead. A hidden operation still cuts, posts and simulates. It is saved per operation as `hidden` (left out when false, so the sidecar format stays 10) and set by `machining.operation.edit {operation, visible}`. Eyes make no undo step, like the rest of the Machining project.
  - The design tools' right-click menus (bodies, faces, features, sketches, folders, History, empty space in the view) stay shut in this workspace, and a right-click there selects nothing (`machining::blocks_menu`). Holding the left button still opens Select Other, and the view cube's, toolbar's and named views' menus still open.
  - A 2D drop-down row's tooltip has the operation's picture too (`ui_kit::Item::tip_picture`).
  - Upstream hooks: two `Target` variants and five short calls in `context_menu.rs`, and one call in `browser.rs` after the design's rows.
- **Card pages**: Setups and Stock.
  - Setups: the setups with New/Edit/Remove Setup; under Operations, the New/Edit/Remove Operation buttons in a row on the left, then the setup's operations as a list in run order. Dragging one up or down sends `machining.operation.move {operation, index}`; post and simulation follow the list.
  - Stock: Stock Size with three choices: Model bounding box; Bounding box plus offset (X-, X+, Y-, Y+, Z-, Z+, 0 to start); Stock Dimensions (X:, Y:, Z:, with Center model to stock or Model at stock lower left corner). The viewport shows the stock while values are typed or dragged; a finished edit sends `machining.setup.edit`.
  - The user asked for radio buttons here, so these are egui radio buttons rather than the kit's segmented control.
- **Stock modes** (sidecar format 7): `{mode: "model_box"}`, `{mode: "offset", x_minus, x_plus, y_minus, y_plus, z_minus, z_plus}`, `{mode: "fixed", x, y, z, place: centre|lower_left}` (a missing `place` is centre, as before). The older `{mode: "from_model", side, top, bottom}` still loads and works (it is the same as six offsets) and stays the engine's default for a setup made by a command, so programs calling the commands see no change. A fixed block's bottom stays on the model's bottom either way.
- **Crate names**: `feature-machining` and `engine-machining`, so they can't collide with upstream's planned CamCraft or its `feature-cam` / `engine-cam` (lift cams).
- **Toolpath maths in `feature-machining`, not `solidcore/`**: this deliberately breaks the upstream layering rule, to keep the fork separate.
- **Sidecar file, not the design file**: the project is saved as `<design stem>.machining.json` beside the design.
  - SolidCraft's design format and undo are untouched.
  - CAM commands are `read_only` + `noundo` as far as the design is concerned.
  - A sidecar that exists but can't be read is never overwritten. Commands refuse until it is fixed.
  - A sidecar from a newer format is refused, not half-read.
- **Project store**: kept in memory per session `uid`.
  - Once the design has a path, it is written after every change.
  - Before the design's first save it lives in memory; the first save (or a Save As) writes it, from the card's frame hook `save_with_design`, but only if this session used Machining.
  - So there is no Save button. `machining.save` stays a command for scripts.
- **Ribbon**: "Machining" is a specialty tab after Weldments, hideable like Sheet Metal. Its label is the same in every language (English only, like all fork text).
  - Two buttons: **Setup** (`machining.project`, opens the card; New Setup is inside it) and **Tool Library**.
  - Card refusals drop the engine's "invalid parameters for `cmd`:" prefix.
  - Text fields use SolidCraft's shared kit, which types in a monospace font; left as is (changing it is an upstream kit change).
- **English only**: Machining strings have no translations. `machining::english_only` exempts them from the two complete-catalog checks.
- **Stock** (bite 2): either the model's box plus margins (side, top, bottom), or a fixed block centred on the model in XY with its bottom on the model's bottom.
  - The model box is the union of the `bbox` of every body from `inspect.measure` (exact geometry).
  - A fixed block smaller than the model is refused.
- **Work origin** (bite 2): a stock corner or the centre, at the stock top or bottom. Default is front-left (-X, -Y) at the stock top.
  - Bite 14 added turned axes and a chosen point. Z is always the design's Z: there is no flipped setup.
- **Sidecar format 2** adds `stock` and `origin` per setup. Format 1 files load with the defaults.
- **Card edits**: dragging a length only updates a draft, which is sent on release. Each send writes the sidecar.
- **Viewport overlay**: while the card is open, the chosen setup's stock box (accent colour) and its work-zero axes (theme axis colours) are drawn. The hook is one line in `viewport.rs`.
- **Tool library** (bite 3): per user, not per design, at `<data dir>/Machining/tools.json`. On Windows that's `%LOCALAPPDATA%\SolidCraft\Machining\tools.json`.
  - Until the first change it is a starter kit for a 6040 in wood, and nothing is written.
  - An unreadable library file is never overwritten.
  - Tools are validated: sizes, flutes 1–12, stepdown ≤ flute length, stepover 1–100 % of the diameter, rpm ≤ 60,000, feeds ≤ 20,000 mm/min, V and point angles.
  - Operations will copy the tool they use into the project (bite 4), so library edits never change a saved toolpath.
- **GRBL 1.1f facts to respect in the post**:
  - No tool changes (M6).
  - No canned drilling cycles (G81–G89).
  - G2/G3 arcs are fine.
  - Units G21, plus G90/G17/G94.
- **2D Contour** (bite 4): follows the outer outline of one flat face square to Z, picked in the design (the card's New Contour uses the current face selection).
  - The outline is read from the exact face: lines stay lines, circle edges become true arcs (bulges), any other curve is sampled within 0.005 mm. Only the face's outer loop is cut so far.
  - Offsetting uses `cavalier_contours` (MIT/Apache, already a dependency of `crates/io`): one tool radius plus stock to leave, outside or inside; "on the line" doesn't offset.
  - Depth runs from the stock top to the face's height plus the bottom offset (negative cuts into the spoilboard), in equal passes no deeper than the tool's stepdown. A depth past the flute length is refused.
  - Climb by default: clockwise outside, anticlockwise inside, for a clockwise spindle.
  - Moves: rapid to the clearance height, rapid to 1 mm above the stock, plunge at the plunge feed, cut at the cutting feed, rapid back up. No ramps, lead-ins or holding tabs yet: a through-cut part comes loose on the last pass.
  - Time estimate uses 3000 mm/min for rapids.
  - The card draws the chosen operation's toolpath while it's open: cuts in orange (apart from the green stock), rapids thin and dim. The path is worked out again when the operation, the project or the design changes.
  - The library tool is copied into the operation; changing the operation's tool copies the new one in.
- **Pocket** (bite 6): select the pocket's flat floor and click **New Pocket** (`machining.operation.add` with `kind: "pocket"`). Clears everything inside the floor's outer outline down to the floor plus the bottom offset.
  - Islands: inner loops of the floor whose wall rises (a boss standing on it) are kept, with stock to leave round them. Inner loops whose wall goes down (a hole in the floor) are ignored: the floor is cleared over them. A loop whose wall can't be read counts as an island.
  - Rings (`cavalier_contours` shape offsets, which handle islands): the first a radius plus stock to leave inside the wall and outside each island, then one stepover (the tool's) further each time. Clearing stops when no ring fits 0.9 of a radius further in, so nothing in the middle is missed.
  - Each depth pass runs the rings from the middle out, so it finishes on the wall. Rings join with a short cut when the next starts within 1.5 stepovers; otherwise the cutter lifts 1 mm above the stock, moves, rapids down to 0.5 mm over the last pass's depth (already cleared), and plunges.
  - Climb by default: anticlockwise round walls, clockwise round islands. Conventional turns them all.
  - Square inside corners keep a fillet the cutter's radius, as with any round cutter.
  - No ramp or helix entry yet: each pass plunges straight down at the plunge feed. Fine for flat end mills in wood at shallow stepdowns.
  - A pocket has no cut side or holding tabs; setting either is refused.
- **Sidecar format 4** allows pocket operations. Format 3 files load unchanged; an older build refuses a format 4 file rather than half-reading it.
- **Holding tabs** (after bite 5): each contour has a tab count (0, the default, for none; older projects load with none), width (6 mm) and height (1.5 mm).
  - Tabs are spread evenly by length along the cutter's path, the first half a gap from the start, so the plunge never lands on one.
  - Only passes below the tab top (bottom + height) change: over each tab the cutter rises to the tab top for the tab width plus the cutter's diameter, so the cutter's edge never enters the tab. Steps up and down are straight Z moves at the plunge feed; no ramps yet.
  - Arcs split at a tab's edge stay arcs.
  - Refused: tabs as tall as the whole cut, or more or wider tabs than fit in 80 % of the path.
  - The card shows Holding tabs, then Tab width and Tab height once there's at least one.
- **GRBL post** (bite 5): the card's **Post for GRBL** writes `<design>-<setup>.nc` beside the saved design (`machining.post`; `path` writes elsewhere). Maths in `feature-machining/src/post.rs`, tested on its own.
  - Header: a title and the work zero in words, then `G21 G90 G17 G94`, `G54`, and a lift to the safe height (the highest clearance) before any sideways move.
  - Coordinates are work coordinates: design minus the setup's work zero. Three decimals.
  - `M3 S<rpm>` then a 3 s dwell (`G4 P3`) whenever the speed changes.
  - At the end and before each tool change it parks: `M5`, `G53 G0 Z0`, `G53 G0 X0 Y0` (machine zero, Z first), then `M30`, or `M0` and the next tool. `G53` needs a homed machine, which the program's heading says. After a change the next cut's X Y is reached with Z still up.
  - A different cutter (not just different feeds) stops the spindle, lifts, and pauses with `M0` and a comment to fit the cutter and zero Z again. No `M6`, no `T` words, no canned cycles.
  - Rapids never move sideways and down together: a climbing rapid moves Z first, a descending one Z last.
  - Arcs are `G2`/`G3` with `I`/`J` from the start. An arc whose radii differ by over 0.002 mm, or shorter than 0.01 mm, is written as `G1` (GRBL refuses the first and reads the second as a whole circle).
  - Lines stay under GRBL's 80 characters; comments are plain ASCII without brackets.
  - Bite 2's "a fixed block smaller than the model is refused" was not enforced on edit; `machining.setup.edit` now checks it.
- **Drilling** (bite 7): `New Drill` takes every round hole wall in the selection (cylinder, axis along Z, circle edges). A boss side is refused. Maths in `toolpath::drill`.
  - A tool within 0.05 mm of the hole plunges; a wider tool is refused; a narrower end mill bores. A drill never bores.
  - Plunge: with a peck depth it lifts to stock top + 1 between pecks; 0 means one plunge. Depth counts to the tip (no drill-point allowance).
  - Bore: a helix of half-turn arcs, pitch = the tool's stepdown, then one flat turn and a move to the centre. Holes wider than about twice the tool get rings stepping out by the stepover, innermost first, so no loose slug is left.
  - Holes are cut nearest-next. In the post, helices are `G2`/`G3` with a `Z` word.
- **Adaptive clearing** (bite 8): `New Adaptive` clears a floor like a pocket (same islands), but each sideways bite is kept to about the **load width** (default a tenth of the tool), so each **level** can be deep (default twice the tool, within its flutes). Maths in `toolpath/adaptive.rs`; a plan is made once in XY and cut at every level.
  - A grid of cells (a sixth of the load, at most a 24th of the tool) records what is still uncut. Each walk steps an eighth of the tool at a time along the edge of the material, trying directions from the most into the material to the least, and takes the first whose newly cut area per mm is under 0.9 of the load (the grid's error margin). Simulated on a fine grid in the tests, full-depth bites stay within about 1.2 of the load.
  - The cutter's centre is checked against the exact offset outline (with a margin for the chord between steps), so walls and islands are never touched.
  - Entry: a helix (radius up to 0.9 of the tool's radius, one stepdown a turn, then a flat turn) where there is most room; a straight plunge where there is no room for one.
  - Between walks: through cleared space at the cutting depth when the way is clear; otherwise a hop. A hop whose straight line stays inside the reach outline lifts only 0.5 mm above the level's top, and drops fast to 0.5 mm above the level when the spot is already clear; others lift 1 mm above the stock.
  - A walk that finds only scraps is taken back out of the plan, and its start isn't tried again.
  - The walks leave a strip a load wide along the walls; each level ends with a pass round every wall and island. Where that pass would bite wider than 1.2 loads (corners), rings a load further in go first; a ring that would still bite wider than 1.5 loads is cut in the tool's stepdown passes (bites up to about 0.6 of the tool, 1 mm deep).
  - The search for the next spot runs on a coarse grid (an eighth of the tool) with half a cell of slack, which keeps the sample plate's plan under a second in a release build.
  - Drills and V-bits are refused; loads outside 2–50 % of the tool are refused (wider: use a pocket).
- **Sidecar format 5** adds the `adaptive` operation kind (format 4: pockets, drilling, tabs).
- **Renamed from CamCraft to Machining** (after bite 8). The tab, card, strings (`ui.machining.*`), sidecar (`<stem>.machining.json`) and tool library folder (`Machining/`) all moved. Old files are still read: a `<stem>.camcraft.json` is loaded when the new sidecar is missing, and `CamCraft/tools.json` when the new library is missing; each is written under the new name at the next change and the old file is left alone. Upstream's own mentions of its planned CamCraft (ROADMAP, RFC 0001) are left untouched.
- **Setup names** are edited in the card's Name row: Enter or leaving the field renames; a blank name is refused and the field goes back. New setups still start as "Setup N".
- **Simulation** (bite 9): the card's Simulate button replays the setup's posted program against the stock (`machining.simulate`, maths in `sim.rs`). Play runs the whole job in 30 s at 1×; the Time slider jumps to any moment.
  - The post records every motion it writes (`Program::moves`, design coordinates), and the simulation replays exactly that list, dog-leg rapids and moves between operations included: what is simulated is what goes to the router.
  - The stock is a height map of columns (about 400,000 from the card, a million by default). Each move is swept with the cutter's real end: flat, ball, V-bit cone or drill point. Arcs become chords a quarter of a column off; ramps are cut as level steps 0.02 mm apart in height.
  - It reports a rapid that takes over 0.05 mm of stock, and stock standing over 0.05 mm above the flutes where the cutter cuts (the shank would rub). Only columns well inside the cutter count, so grid slivers at its edge don't raise false alarms. The stock is checked across a whole stretch before it is cut, so a rapid ramping through stock is caught.
  - The engine keeps the last simulation: moving forward carries on from where it stopped; moving back goes on from the nearest of up to 24 states kept on the way (at most 100 MB). Any change to the design or setup starts again.
  - Simulate (on the card and the ribbon) is a toggle: while a simulation shows it reads Hide. The setup's right-click item always simulates.
  - Shuttle buttons: to the start, rewind, play/pause, fast forward, to the end. Rewind and fast forward run at 3 times Play's pace. Speed is 0.1, 0.5, 1, 1.5, 2, 5 or 10×, changed at any time; it scales all three.
  - Red ticks on the Time slider mark each problem of the whole program: rapids into stock, shank rubs and gouges (cuts into the part). A click within 5 points of a tick goes exactly there. `machining.simulate` with `problems: true` lists them; a gouge is timed by replaying the program and noting when the last of the columns it is judged by goes below the design.
  - Show stock / Translucent stock: the stock (the box, or the cut stock while simulating) is green (`sel_face_kept`), see-through or solid, or not drawn. Amber (stock left above the part) shows only at the end of the program; until then the stock is green. The cutter and a red cross at each problem so far always show. Both settings and the speed last until the app closes.
  - The viewport draws the stock as cut (body colour, cut surfaces tinted, columns drawn farthest first), the cutter, and a red cross at each problem. The card shows time, the operation, the volume removed and up to five warnings.
  - The test posts a contour, pocket, adaptive, bore and drill together and simulates them: no crashes or rubs, every floor at its height.
  - The Machining and Tool Library cards scroll their rows when they would run past the window's bottom edge (`machining::scrolling`). The kit card only scrolls once it is taller than the whole window, but these cards open lower down, so their last rows used to fall off the screen.
- **Design check** (after bite 9): `machining.simulate` with `check: true` compares the stock as it stands with the design. The card always asks for it.
  - The design's top is read with exact rays straight down (`view.pick`, from just above everything), one per drawn column, at the centre of the middle stock column it covers. The rays are cast once per design revision, setup and drawing size, then kept with the simulation (about 16,000 rays for the card, under a second in a debug build).
  - Stock cut more than 0.05 mm below the design is a gouge, drawn red; stock standing more than 0.05 mm above it is "left", drawn amber. Where a ray meets no body there is no part, and nothing is judged.
  - A column is judged with its neighbours (one stock column each way): a gouge needs all of them below the design, left needs all of them above. So a wall that falls between columns, or an arc cut as chords, is not reported. Left also needs the drawn column (the lowest of those it covers) above the design, so a column straddling a wall isn't painted amber at the wall's foot.
  - The card shows the gouged area and deepest gouge, and the area and thickest stock left. Left stock is normal mid-job and where you meant it (tabs, a face you haven't machined yet); gouges never are.
  - Only shown bodies count, as `view.pick` sees them; a hidden body is not part of the check.
  - Drawing fix found here: the viewport uses a perspective camera, and drawing columns row by row from the far corner let a tall wall cover floor in front of it. Columns are now drawn by their distance from the eye (in columns, X plus Y), which never draws one over a column it hides.
- **Stepdown per operation** (after the design check): each operation's Stepdown row offers Automatic, Passes or Pass depth (the kit's segmented control, which is its radio-button group).
  - Automatic is what each kind did before: contours and pockets use the tool's stepdown; adaptive clearing levels twice the tool deep, within its flutes; drilling plunges by the Peck depth (0 drills in one go) and bores at the tool's stepdown a turn. The note under the row says the value.
  - Passes: that many equal passes. Pass depth: equal passes no deeper than that. For drilling a pass is a peck (plunges) or a helix turn (boring); the Peck row only shows under Automatic.
  - Both numbers are kept whichever mode is on, so switching back and forth keeps what was typed. A number not typed yet starts at what the operation cuts now (the toolpath's pass count, or the automatic depth).
  - Commands: `stepdown: {mode?: auto|passes|depth, passes?, depth?}` on `machining.operation.add`/`edit`. Adaptive's old `level_depth` is still accepted and means `{mode: depth, depth}` (0: auto).
  - Sidecar format 6 stores `stepdown` on every operation; an older adaptive operation's `level_depth` is read as its pass depth and no longer written. The card's separate Level depth row is gone.
- **One body per setup** (bite 13): New Setup asks for a body before anything else (`machining/body.rs`).
  - The card shows only a "Select body" box until there is one: the only body showing is taken by itself, else the one clicked. Hiding bodies until one is left works too, before or during the wait. The setup is then named `<body>_Setup N`.
  - While a setup is worked on, the view leaves the other bodies out (`machining::hides`, asked by `SolveApp::body_visible`, the viewport's scene keys, the Browser's eyes and the Show/Hide menu). It is the view's own doing: nothing in the design, its undo steps or its file changes. A body the user shows meanwhile is shown. Closing the card, leaving the workspace or removing the setup brings them back.
  - After Remove Setup no setup is chosen, even when others are left; the Setup list then offers them. Opening the workspace chooses the first.
  - The setup's stock, toolpaths and design check use its body only. A setup with no body (from before) still uses every body together.
- **Multipart Array** (bite 13): `Setup::array` is `single`, `count` (columns, rows, spacings: the stock grows to hold them) or `fill` (spacings: as many as a fixed stock holds). `feature-machining/src/array.rs` lays them out; at most 1,000 parts.
  - The copies are never bodies. The view draws them see-through (`machining/copies.rs`) in the slot a dialog's preview uses; the renderer keeps the last scene it was given, so taking them away hands it an empty one.
  - The toolpath and the simulation are the first part's alone; the simulated stock is the part of the block up to its neighbours. The posted program cuts every part, one operation on all of them before the next, so the cutter is changed no more than for one.
  - `too_close` (toolpath, post and simulation) says when a cut round one part would run into the next.
  - Sidecar format 8 adds `body` and `array` to a setup.
- **Number fields** (bite 14, `machining/numeric.rs`): every number in Machining goes through `numeric::length` or `numeric::number`, never the kit's fields directly.
  - Nothing outside the field hears of a number while it is typed; it counts once, on leaving the field (Enter, Tab, a click elsewhere). Escape leaves the old value. Dragging still updates live.
  - In the card a refused size goes back to the last good one, and the reason shows under the card's tabs. In a dialog it stays as typed, with the reason, and OK is off.
  - Every tab's rows have ids of their own (`tab_page`), so a field never takes over the one in its place on another tab.
  - Why: each key used to send an edit; a stock too small for the part (the "1" of "150") was refused, the old value came back and the text was rewritten under the cursor.
  - Enter is noted before the card is drawn (`numeric::note_enter`): the card's window takes the key before the dialogs see it.
  - Only digits, one decimal point (`.`) and, where a value may be negative, a leading `-` get in. A comma is dropped, so "1,200" is 1200. Pasted text is taken only when all of it is a number. No unit or sum can be typed here, unlike the rest of SolidCraft.
- **Setup dialog tabs** (bite 14, `machining/form.rs`), from public CAM documentation and general conventions, with our own words. No commercial CAD program was opened or driven for it (project rule).
  - Setup: name; work zero from the stock's box, the part's box, the design origin or a chosen point (typed, or picked on the part: the dialog steps aside until a corner is clicked); nine positions and three heights; which design direction the machine's X runs along (quarter turns). Positions are as seen from the machine's front, so they turn with the axes.
  - Stock: the card's Stock page itself, working on the dialog's copy. The same/each and rounding rows show only while the offsets are chosen. The array section is the same code as before.
  - Post Process: program name (also the file's name), comment, work offset G54 to G59.
  - OK sends it all as one `machining.setup.edit`; it stays off while the part doesn't fit the stock.
- **Stock additions** (bite 14): one offset for all four sides or one each; sizes rounded up to a multiple (shared by both sides in X and Y, on top in Z); a fixed block placed from its sides axis by axis; another body's box (`stock_body`; reported as a fixed size, and turned into one by any other stock or array edit).
- **Turned axes**: only the post turns. `Program::moves` stays in design coordinates, so the simulation and preview need nothing.
- **Sidecar format 9** adds all of the above to a setup. Older files load with the defaults and post the same program.
- **The rest of the 2D operations** (bite 15): Face, Slot, Trace, Thread, Bore, Circular, Engrave and 2D Chamfer, twelve kinds in all (`operation/more.rs`, `toolpath/{facing,slot,round,edges,engrave}.rs`). Sidecar format 10.
  - The Operation dialog follows the design's selection while it is open: a click on another face adds it (bite 16). A face the kind can't use is refused with what to pick instead. `kinds.rs` holds the fields only some kinds have; they go to the engine in `options`.
  - Facing is posted once for a whole array; the others once a part.
  - Trace, Engrave and a sharp edge's Chamfer cut below the design's surface on purpose: the design check expects those cuts (`marks`), so they are no gouges.
  - Thread mills are simulated by their neck, so the thread itself doesn't show.
  - Tooltips' pictures and the tool's side view are drawn in `figures.rs`, our own drawings.
- **Tool library format 2**: tools say whether they are metric or imperial (worked out from the diameter when missing) and may have a shank of another size; thread mills. A format 1 library gains one thread mill when read. Lists are by type, then diameter, and show one system at a time.
- **Several faces in one operation** (bite 16, sidecar format 11): every kind takes any number of `faces`. A format 10 `face` is read as a list of one.
  - Each face is cut down to its own height, the highest first, then the nearest (`toolpath::in_turn`). An error says which face it is about, by X, Y and height.
  - Face with Area on the whole stock goes to one height only, so faces at several heights need Area on the picked faces.
  - Two halves of one hole (common in STEP files) count as one hole.
  - In the dialog a click adds a face or edge and a click on a picked one takes it out; Clear Selection empties the list. A click on nothing, or on something the kind can't use, changes nothing.
- **Alike** (`Operation.alike`; "All faces on the same plane", "All holes with the same diameter"): the operation keeps the faces picked, and what is like them on the same body is found from the exact geometry every time (`geometry::alike`, command `machining.alike`), so a hole added later is cut too.
  - Left out: faces looking the other way, holes with part of the body over them (they come up from below), rounded corners, and for Slot whatever isn't a slot.
  - Taking one of the found faces out by hand turns it off and keeps the others.
- **Tool units** (bite 16): a tool's `units` decides both its list and what its sizes show in. Before, every size showed in mm, so the Imperial list looked as if it held metric tools. The Tool Library has Metric (mm) / Imperial (in) buttons under the tool's type; inch sizes can be typed as fractions (1/8), feeds are in in/min. Values are still kept in mm. Library format 3: when an older library is read, a tool whose name gives its diameter takes the system the name uses ("6.35 mm …" is metric), any other without `units` gets them from its diameter, and the first starter kit's "3.175 mm" cutters are renamed "1/8 in".
- **Finished surfaces in the part's colour**: while simulating, a floor cut down to the design, and the stretch of a wall the design has too, are drawn solid in the body's own colour. `machining.simulate`'s check gives the design's height in each column (`design`) for this.
- **Left out**: round and tube stock (the simulation's stock is a box), turning, and tilted setups. (Flipped setups came later.)
- **Amber "stock left" text** shows only once the simulation is at the end, like the amber drawing.
- **Sidecar format 3** adds `operations` per setup. Setups and operations share one id sequence. Format 2 files load with no operations.
- **3D operations** (bite 17, sidecar format 12: older builds can't open a project saved with it). Eighteen kinds behind one `Kind::Surface(Surfacing)`, told apart by `Strategy` (`operation/surfacing.rs`): Adaptive, Pocket, Steep and Shallow, Flat, Parallel, Scallop, Contour, Ramp, Pencil, Spiral, Radial, Morphed Spiral, Project, Blend, Morph, Flow, Geodesic, Corner. Same set as Fusion's 3D menu; how each works is our own. 3-axis only: the tool stays upright, so nothing is cut under an overhang.
  - The engine reads the setup's body as triangles (0.005 mm chord) and drops the cutter's real end onto them (`feature-machining/src/surface.rs`); every kind builds on that one height, so none can cut into the body. Picked faces only bound where passes run; the rest of the body is still kept clear of.
  - No pick means the whole body. Flow needs faces; Project, Blend and Morph need edges (Blend and Morph exactly two curves; edges that meet end to end are joined). Any shape of face can be picked, and there is no Same Plane box for these.
  - The project command's kind id is `project_curves`, as `machining.project` is the Setup command.
  - Toolpaths are kept in memory for each design revision, operation and stock (`engine-machining/src/surfacing.rs`), as they can take seconds.
  - Rings of a clearing pass are joined at depth only where the straight way between them is clear of the body; else the tool lifts.
  - The 2D adaptive planner could come back to the same sliver for ever; it now gives up on one that yields nothing.
  - Simulating is two to three times faster: moves over the stock and columns already below the tip are passed over.
  - An operation that can't be cut as set (often too short a tool) says why at the top of the card as soon as OK is pressed.
  - The engine tests use a tool library of their own in the temp folder; before, they read the user's.
  - Pictures: `ui-egui/src/machining/solid_figures.rs`. Icons are ones the app already had.

- **Tabs per workspace.** The ribbon's + listed Design's tabs in every workspace and changed Design's choice from any of them, so a click in Machining hid a Design tab unseen.
  - Machining now lists its own tab (ticked, can't be switched off) and the Design tabs, all off to start with. A drawing's tabs are fixed, so its + lists none.
  - An open sketch's tab shows in Machining too, as a sketch begun from a ticked Model tab must be finished there.
  - The user chose to use Design's Inspect tab as it is, added with the +, over an Inspect panel of Machining's own.

- **Flip Z, stock corners, windows that move.**
  - A flipped setup turns the design half round its X axis, so machine X stays as chosen and every strategy, check and the post work unchanged on the turned part.
  - The Setup dialog asks for the axes first, then the zero, as the corners are named as seen along the axes.
  - The stock's eight corners are large points while the Setup page is open; a click on one is the zero. Pick a corner puts the dialog aside to turn the view.
  - The Setup dialog stays modal but moves by its title bar (`ui-kit`'s `ModalHost::offset`). A click outside no longer cancels it, as a near miss of a corner would lose what was typed. The card is hidden meanwhile.
  - A zero picked in the design is kept in design coordinates, so flipping leaves it where it was.

- **Browser order, tool names, a solid cutter, stock round an array.**
  - Machining's rows come first in the Browser: below the design's, a big design pushed them out of sight.
  - A typed tool name is kept however its field is left (Escape drops it) and goes with any other change; it used to need Enter. A new tool is called New tool, with its name selected to type over.
  - The simulated cutter is a shaded solid from the tool's own sizes, sorted by depth and drawn between the stock behind it and in front of it. It and its arrows turn clockwise while the simulation moves, at a speed that can be followed, not the spindle's.
  - `border` on both arrays is stock left round the outside of all the parts. Counting rows and columns, the stock grows by it; filling a fixed stock, the parts keep off the edge by it.

- **Triangular holding tabs.** Tabs are rectangular (the default, and what older projects have) or triangular.
  - Rectangular: the cutter stops sideways while it goes straight up or down, which can scorch wood.
  - Triangular: it climbs over half the tab's width while moving on, crosses level for its own diameter, and comes down the same way. The level part makes up for the cutter's width: what is left is a triangle of the width and height asked for. Without it a wide cutter would shave the top off.
  - Every pass keeps to the one slope. Up goes at the cutting feed; down is held so Z never goes faster than the plunge feed. On an arc the slope is a helix (G2/G3 with Z).

- **Holding tabs placed by hand** (project format 16, `Contour.tab_spots`; none spreads them evenly as before).
  - Places are kept in design coordinates on the face's outline, so flipping a setup leaves them. The cutter's path takes each at its nearest point, on the outline it belongs to.
  - Two keep a tab's width plus the cutter's diameter apart along the path, round corners too. The path starts between tabs, as the cutter comes down there.
  - While they are placed, the outline is blue where one can go and red where there is no room, and clicks don't change the faces picked. The count is how many there are.
  - `machining.outlines` gives the outlines; `toolpath::TabPlan` answers where there is room.
- **An operation's own tool.** An operation cuts with a copy of its tool, but the dialog looked the tool up in the library by number, so one changed there since showed as another tool, and picking the right one with that number was not sent.
  - The dialog now opens on the operation's copy, listed as "(as saved)" when the library's differs. Going to the other units and back returns to it. Any tool picked from the library is sent.
  - The card shows why the chosen operation can't be cut only while that is so; it was kept until the next command.

- **Setups and tools in the Browser.**
  - A setup's eye (`Setup.hidden`) leaves out its stock, zero, array copies and toolpaths. The body stays, and the setup still cuts, posts and simulates. Older builds ignore the setting, so the format stays 16.
  - Under each operation is its tool. Edit there opens the tool card on the operation's own copy (`machining.operation.edit`'s `tool_changes`); the library and other operations keep theirs.
  - While the pointer is over a setup's row the view shows that setup alone: its body, copies, stock and toolpaths. A click makes it the setup worked on. Its toolpaths are drawn on every part of its array, but facing the whole stock only once, as it is cut.
  - Past 200,000 points the copies' toolpaths are drawn coarser; the first part's never are.

- **Finishing pass and the Linking tab.**
  - Finishing pass (Passes tab, off; Finish amount 0.1 mm): `Finishing` is kept in each kind that has a wall or floor to finish. Contours and bores leave it on the wall only, as they are mostly cut through; facing on the floor; pockets, adaptive, slots and circular milling on both. Not for drilling, threads, traces, engraving, chamfers, or 3D Pencil, Corner and Project.
  - The last pass goes the whole depth at once, as it takes so little. A neck only just wider than the cutter is closed to the roughing, so there the last pass would be a full-depth slot: `finish::unreached` finds such walls and they are cut in the stepdown's passes.
  - Holding tabs are placed on the finished path first and carried over to the roughing path, so they line up.
  - 3D operations are worked out twice, the second time at the finished size. Clearing leaves steps, so its last pass is Steep and Shallow with the same tool. Turning it on there sets the stock to leave to 0 (it starts at 0.3 for a separate finishing operation); turning it off puts it back.
  - Linking tab: how high it lifts between cuts, where plunges start, ramps in place of plunges, and curves onto a wall and off it. The first three are `Operation.linking`, laid over the finished moves by `toolpath::linked`. The curves (`Leads`) need the wall, so contours and the finishing pass of pockets have them. Everything starts as it was, so older operations cut the same.
  - A ramp zigzags over the start of the cut it leads to. A curve is halved until it clears every wall and tab, and left out when none fits.
  - Format 17: an older build would drop the finishing pass without a word.

## Bites
1. Machining tab, card, sidecar project, New Setup. *(done)*
2. Setup: stock and work origin. *(done)*
3. Tool library. *(done)*
4. 2D Contour with toolpath preview. *(done)*
5. GRBL post (first air cut). *(done)*
6. Pocket. *(done)*
7. Drilling/boring. *(done)*
8. Adaptive clearing. *(done)*
9. Simulation. *(done)*
10. Machining as its own workspace, with the tabbed operation editor. *(done)*
11. Browser rows with setup and operation menus, operation order by dragging, the Stock page. *(done)*
12. Browser reordering, shuttle buttons, speeds, problem ticks, green stock with Show/Translucent. *(done)*
13. A body for each setup, shown alone; Multipart Array on the Stock page. *(done)*
14. Numbers taken whole and digits only; the Setup dialog's three tabs. *(done)*
15. The other eight 2D operations, tooltips with pictures, the tool drawing, metric and imperial tools, parking at machine zero, finished surfaces in the part's colour. *(done)*
16. Several faces or holes in one operation, all on the same plane or of the same diameter, tools shown in their own units. *(done)*
17. The 3D operations. *(done)*
18. Each workspace's own tabs in the ribbon's + list. *(done)*
19. Flip Z, the stock's corners as the work zero, dialogs dragged by the title bar. *(done)*
20. Machining first in the Browser, tool names that stay, a solid cutter that spins, stock round an array. *(done)*
21. Triangular holding tabs. *(done)*
22. Holding tabs placed by clicking, and an operation keeps its own tool. *(done)*
23. Setups shown and hidden, tools and hover in the Browser. *(done)*
24. Merged SolidCraft 0.76.0: the ribbon's sections and labels are now in `crates/engine/src/ribbon.rs`, Rust is 1.100.1, and `scripts/machining/one-heavy.sh` compiles the biggest crates one at a time. *(done)*
25. The 3D mouse's keys follow the mode: the 3Dconnexion driver is told Sketch, Model, Machining or Drawing. *(done)*
26. A finishing pass, and the Linking tab's settings. *(done)*
