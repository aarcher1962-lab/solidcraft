//! Machining's commands (`machining.*`). The CAM project lives beside the design in its sidecar
//! file ([`solidcraft_feature_machining::sidecar_path`]), never in the design, so SolidCraft's
//! design format and undo history are untouched: these commands change no design data.
//!
//! The project of each open design is kept in [`store`], keyed by the session, and written to
//! the sidecar after every change once the design has been saved somewhere.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use solidcraft_engine::cmd::CommandSpec;
use solidcraft_engine::params::bad;
use solidcraft_engine::schema::{TypedContract, output_schema_for};
use solidcraft_engine::{Result, Session};
use solidcraft_feature_machining::{Array, Bounds, Layout, Operation, ProgramOptions, Project, Setup, Stock, WorkOrigin, turned_over};

pub mod geometry;
pub mod ops;
pub mod post;
pub mod simulate;
pub mod store;
mod surfacing;
pub mod tools;

const PROJECT_CONTRACT: TypedContract<ProjectParams> = TypedContract::new();
const SAVE_CONTRACT: TypedContract<SaveParams> = TypedContract::new();
const SETUP_ADD_CONTRACT: TypedContract<SetupAddParams> = TypedContract::new();
const SETUP_EDIT_CONTRACT: TypedContract<SetupEditParams> = TypedContract::new();
const SETUP_REMOVE_CONTRACT: TypedContract<SetupRemoveParams> = TypedContract::new();
const TOOLS_LIST_CONTRACT: TypedContract<tools::ListParams> = TypedContract::new();
const TOOLS_ADD_CONTRACT: TypedContract<tools::AddParams> = TypedContract::new();
const TOOLS_EDIT_CONTRACT: TypedContract<tools::EditParams> = TypedContract::new();
const TOOLS_REMOVE_CONTRACT: TypedContract<tools::RemoveParams> = TypedContract::new();
const OPERATION_ADD_CONTRACT: TypedContract<ops::AddParams> = TypedContract::new();
const NEW_OPERATION_CONTRACT: TypedContract<ops::NewParams> = TypedContract::new();
const OPERATION_EDIT_CONTRACT: TypedContract<ops::EditParams> = TypedContract::new();
const OPERATION_REMOVE_CONTRACT: TypedContract<ops::RemoveParams> = TypedContract::new();
const OPERATION_MOVE_CONTRACT: TypedContract<ops::MoveParams> = TypedContract::new();
const OUTLINES_CONTRACT: TypedContract<ops::OutlinesParams> = TypedContract::new();
const ALIKE_CONTRACT: TypedContract<ops::AlikeParams> = TypedContract::new();
const TOOLPATH_CONTRACT: TypedContract<ops::ToolpathParams> = TypedContract::new();
const POST_CONTRACT: TypedContract<post::PostParams> = TypedContract::new();
const SIMULATE_CONTRACT: TypedContract<simulate::SimulateParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("machining.project", "Machining Project", solidcraft_engine::checked!("machining.project", project))
        .icon("list")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&PROJECT_CONTRACT)
        .output(output_schema_for::<ProjectReport>)
        .params("→ the design's machining project: setups, the sidecar file it is kept in (sidecar?) and whether it is written (saved)"),
    CommandSpec::new("machining.save", "Save Machining Project", solidcraft_engine::checked!("machining.save", save))
        .icon("save")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&SAVE_CONTRACT)
        .output(output_schema_for::<ProjectReport>)
        .params("→ writes the machining project beside the design (`<design>.machining.json`); refused until the design is saved"),
    CommandSpec::new("machining.setup.add", "New Setup", solidcraft_engine::checked!("machining.setup.add", setup_add))
        .icon("new")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&SETUP_ADD_CONTRACT)
        .output(output_schema_for::<SetupChanged>)
        .params("name? (default <body>_Setup N), body? (the name of the body it cuts; default every body together, as one part) → setup (its id), project"),
    CommandSpec::new("machining.setup.edit", "Edit Setup", solidcraft_engine::checked!("machining.setup.edit", setup_edit))
        .icon("edit")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&SETUP_EDIT_CONTRACT)
        .output(output_schema_for::<SetupChanged>)
        .params(
            "setup (id), name?, visible? (draw its stock and toolpaths), stock? ({mode: \"model_box\"} the bodies' box, {mode: \"offset\", x_minus?, x_plus?, y_minus?, y_plus?, z_minus?, z_plus?, round?} \
             mm past each side of it, {mode: \"from_model\", side, top, bottom, round?} the same with one margin for the four sides (round: sizes rounded up to a multiple), \
             or {mode: \"fixed\", x, y, z, place?: centre|lower_left|{at: {x?, y?, z?: {side?: low|centre|high, offset?}}}} in mm, its bottom on the bodies' bottom unless placed), \
             stock_body? (a body whose box is the stock; \"\" for none), program? ({name?, comment?, work_offset?: 54 to 59}), \
             array? ({mode: \"single\"}, {mode: \"count\", columns, rows, spacing_x, spacing_y, border?} that many copies along X+ and Y+, the stock \
             growing to hold them, or {mode: \"fill\", spacing_x, spacing_y, border?} as many as a fixed stock holds; border is stock left round the outside of them all; mm), \
             origin? ({from?: stock|part|design|point, corner?: front_left|front_right|back_left|back_right|centre|front_centre|back_centre|left_centre|right_centre, \
             height?: stock_top|stock_bottom|middle, point?: [x, y, z], turn?: x_plus|y_plus|x_minus|y_minus (the design direction the machine's X runs along), flip?: bool (the machine's Z+ is the design's Z-, to cut the underside: stock, \
             copies and heights are then as the part lies upside down)}; \
             corners are as seen from the machine's front) \
             → setup, project (each setup's stock_box, layout ({columns, rows, parts, step}) and origin_point in design coordinates, or problem)",
        ),
    CommandSpec::new("machining.setup.remove", "Remove Setup", solidcraft_engine::checked!("machining.setup.remove", setup_remove))
        .icon("delete")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&SETUP_REMOVE_CONTRACT)
        .output(output_schema_for::<SetupRemoved>)
        .params("setup (id) → removed, project"),
    CommandSpec::new("machining.tools.list", "Tool Library", solidcraft_engine::checked!("machining.tools.list", tools::list))
        .icon("library")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&TOOLS_LIST_CONTRACT)
        .output(output_schema_for::<tools::LibraryReport>)
        .params("→ tools (each with chip_load, mm per tooth), path (the library file), saved. The library is per user, not per design"),
    CommandSpec::new("machining.tools.add", "New Tool", solidcraft_engine::checked!("machining.tools.add", tools::add))
        .icon("new")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&TOOLS_ADD_CONTRACT)
        .output(output_schema_for::<tools::ToolChanged>)
        .params("kind? (flat_end_mill default, ball_end_mill, v_bit, drill, thread_mill), units? (metric|imperial), name? → tool (its id), library. Starts from sizes and feeds for a hobby router in wood"),
    CommandSpec::new("machining.tools.edit", "Edit Tool", solidcraft_engine::checked!("machining.tools.edit", tools::edit_tool))
        .icon("edit")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&TOOLS_EDIT_CONTRACT)
        .output(output_schema_for::<tools::ToolChanged>)
        .params(
            "tool (id), changes ({name?, shape? ({kind: flat_end_mill|ball_end_mill} | {kind: v_bit, tip_angle, tip_diameter} | {kind: drill, point_angle} | {kind: thread_mill, tooth_angle, neck_diameter}), units? (metric|imperial), shank_diameter?, \
             diameter?, flutes?, flute_length?, stickout? (mm), cutting? ({spindle_rpm?, feed?, plunge_feed? (mm/min), stepdown? (mm), stepover? (share of the diameter)})}) \
             → tool, library. Refused, changing nothing, when the tool could not cut",
        ),
    CommandSpec::new("machining.tools.remove", "Remove Tool", solidcraft_engine::checked!("machining.tools.remove", tools::remove))
        .icon("delete")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&TOOLS_REMOVE_CONTRACT)
        .output(output_schema_for::<Value>)
        .params("tool (id) → removed, library"),
    CommandSpec::new("machining.operation.add", "New Operation", solidcraft_engine::checked!("machining.operation.add", ops::add))
        .icon("new")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&OPERATION_ADD_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params(
            "setup (id), tool (library tool id; a copy is kept), kind? (contour (default) | pocket: clears inside a floor face's outline, leaving islands | drill: holes by their round walls | adaptive: clears like a pocket in deep levels, each sideways bite kept to about the load | \
             face: levels the stock down to a face | slot | trace: follows edges | thread | bore | circular | engrave | chamfer; 3D, over the setup's whole body or the faces picked: adaptive3d | pocket3d | steep_shallow | flat | parallel | scallop | contour3d | ramp | pencil | spiral | radial | morphed_spiral | project_curves | blend | morph | flow | geodesic | corner), \
             faces? ([{body, index}] for drill, bore, thread, circular (round walls), engrave, trace and chamfer (flat faces); default: every face picked), edges? ([{body, index}] for trace and chamfer; default: every edge picked), options? (the kind's own settings by name, as machining.project lists them, e.g. {pitch: 1.25} or {width: 1}), peck? (drill: mm between chip-clearing lifts, 0 none), \
             face? ({body, index}; default: the face picked in the design; flat and square to Z; a pocket's floor), \
             name?, side? (contours only: outside|inside|on), direction? (climb|conventional), bottom_offset? (mm below (-) or above the face), \
             stock_to_leave? (mm), clearance? (mm above the stock), tabs? (contours only: {count?, width?, height?, shape? (rectangular | triangular: up and down on a slope, never standing still)}: holding tabs left on the deepest passes; count 0 for none, spread evenly; to place them by hand, options {tab_spots: [[x, y, z], ...]}, points on the faces' outlines in the design, or null), \
             load? (adaptive: widest sideways bite, mm; 0 = a tenth of the tool), level_depth? (adaptive: mm per level; 0 = twice the tool, within its flutes; the same as stepdown depth), \
             stepdown? ({mode?: auto|passes|depth, passes?, depth? (mm)}: auto is the tool's stepdown (adaptive: levels twice the tool, \
             within its flutes; drill: the peck, and the tool's stepdown a helix turn); passes: that many equal passes (drill: pecks or turns); \
             depth: equal passes no deeper than that; the other number is kept), \
             finishing? ({on?, amount? (mm)}: the passes leave the amount on walls and floors and one last pass takes it off), \
             leads? ({on?, radius? (mm)}: curves onto the wall and off it; contours, and a pocket's finishing pass), \
             linking? ({lift?: stock|clearance, plunge_from? (mm above the stock), entry?: plunge|ramp, ramp_angle? (degrees)}) \
             → operation (its id), project. A 2D contour round the face's outer outline",
        ),
    CommandSpec::new("machining.contour", "2D Contour", solidcraft_engine::checked!("machining.contour", ops::new_contour))
        .icon("offset")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}]; default every face picked), name? → operation, project. machining.operation.add with kind contour"),
    CommandSpec::new("machining.pocket", "Pocket", solidcraft_engine::checked!("machining.pocket", ops::new_pocket))
        .icon("extrude_cut")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? (the floors; default every face picked), name? → operation, project. machining.operation.add with kind pocket"),
    CommandSpec::new("machining.adaptive", "Adaptive Clearing", solidcraft_engine::checked!("machining.adaptive", ops::new_adaptive))
        .icon("coil")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? (the floors; default every face picked), name? → operation, project. machining.operation.add with kind adaptive"),
    CommandSpec::new("machining.drill", "Drill", solidcraft_engine::checked!("machining.drill", ops::new_drill))
        .icon("hole")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] the holes' walls; default every face picked), name? → operation, project. machining.operation.add with kind drill"),
    CommandSpec::new("machining.face", "Face", solidcraft_engine::checked!("machining.face", ops::new_face))
        .icon("offset_face")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? (the flat faces to cut down to; default every face picked), name? → operation, project. machining.operation.add with kind face"),
    CommandSpec::new("machining.slot", "Slot", solidcraft_engine::checked!("machining.slot", ops::new_slot))
        .icon("slot")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? (each slot's floor, or a wall of a slot that goes right through; default every face picked), name? → operation, project. machining.operation.add with kind slot"),
    CommandSpec::new("machining.trace", "Trace", solidcraft_engine::checked!("machining.trace", ops::new_trace))
        .icon("trace")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), edges? ([{body, index}]), faces? (flat faces, for all their edges); default every edge and face picked, name? → operation, project. machining.operation.add with kind trace"),
    CommandSpec::new("machining.thread", "Thread", solidcraft_engine::checked!("machining.thread", ops::new_thread))
        .icon("thread")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] the round walls of holes or bosses; default every face picked), name? → operation, project. machining.operation.add with kind thread"),
    CommandSpec::new("machining.bore", "Bore", solidcraft_engine::checked!("machining.bore", ops::new_bore))
        .icon("helix")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] the holes' round walls; default every face picked), name? → operation, project. machining.operation.add with kind bore"),
    CommandSpec::new("machining.circular", "Circular", solidcraft_engine::checked!("machining.circular", ops::new_circular))
        .icon("circle")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] the round walls of holes or bosses; default every face picked), name? → operation, project. machining.operation.add with kind circular"),
    CommandSpec::new("machining.engrave", "Engrave", solidcraft_engine::checked!("machining.engrave", ops::new_engrave))
        .icon("text")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] flat faces; default every face picked), name? → operation, project. machining.operation.add with kind engrave"),
    CommandSpec::new("machining.chamfer", "2D Chamfer", solidcraft_engine::checked!("machining.chamfer", ops::new_chamfer))
        .icon("chamfer")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), edges? ([{body, index}]), faces? (flat faces, for all their edges); default every edge and face picked, name? → operation, project. machining.operation.add with kind chamfer"),
    CommandSpec::new("machining.adaptive3d", "3D Adaptive Clearing", solidcraft_engine::checked!("machining.adaptive3d", ops::new_adaptive3d))
        .icon("boundary_fill")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] of any shape, to keep to; default every face picked, none for the whole body), name? → operation, project. machining.operation.add with kind adaptive3d"),
    CommandSpec::new("machining.pocket3d", "3D Pocket Clearing", solidcraft_engine::checked!("machining.pocket3d", ops::new_pocket3d))
        .icon("shell")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] of any shape, to keep to; default every face picked, none for the whole body), name? → operation, project. machining.operation.add with kind pocket3d"),
    CommandSpec::new("machining.steep_shallow", "Steep and Shallow", solidcraft_engine::checked!("machining.steep_shallow", ops::new_steep_shallow))
        .icon("draft")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] of any shape, to keep to; default every face picked, none for the whole body), name? → operation, project. machining.operation.add with kind steep_shallow"),
    CommandSpec::new("machining.flat", "Flat", solidcraft_engine::checked!("machining.flat", ops::new_flat))
        .icon("plane")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] of any shape, to keep to; default every face picked, none for the whole body), name? → operation, project. machining.operation.add with kind flat"),
    CommandSpec::new("machining.parallel", "Parallel", solidcraft_engine::checked!("machining.parallel", ops::new_parallel))
        .icon("drawing_hatch")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] of any shape, to keep to; default every face picked, none for the whole body), name? → operation, project. machining.operation.add with kind parallel"),
    CommandSpec::new("machining.scallop", "Scallop", solidcraft_engine::checked!("machining.scallop", ops::new_scallop))
        .icon("offset_surface")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] of any shape, to keep to; default every face picked, none for the whole body), name? → operation, project. machining.operation.add with kind scallop"),
    CommandSpec::new("machining.contour3d", "3D Contour", solidcraft_engine::checked!("machining.contour3d", ops::new_contour3d))
        .icon("iso_curve")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] of any shape, to keep to; default every face picked, none for the whole body), name? → operation, project. machining.operation.add with kind contour3d"),
    CommandSpec::new("machining.ramp", "Ramp", solidcraft_engine::checked!("machining.ramp", ops::new_ramp))
        .icon("wedge")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] of any shape, to keep to; default every face picked, none for the whole body), name? → operation, project. machining.operation.add with kind ramp"),
    CommandSpec::new("machining.pencil", "Pencil", solidcraft_engine::checked!("machining.pencil", ops::new_pencil))
        .icon("fillet")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] of any shape, to keep to; default every face picked, none for the whole body), name? → operation, project. machining.operation.add with kind pencil"),
    CommandSpec::new("machining.spiral", "Spiral", solidcraft_engine::checked!("machining.spiral", ops::new_spiral))
        .icon("equation_curve")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] of any shape, to keep to; default every face picked, none for the whole body), name? → operation, project. machining.operation.add with kind spiral"),
    CommandSpec::new("machining.radial", "Radial", solidcraft_engine::checked!("machining.radial", ops::new_radial))
        .icon("pattern_circ")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] of any shape, to keep to; default every face picked, none for the whole body), name? → operation, project. machining.operation.add with kind radial"),
    CommandSpec::new("machining.morphed_spiral", "Morphed Spiral", solidcraft_engine::checked!("machining.morphed_spiral", ops::new_morphed_spiral))
        .icon("ellipse")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] of any shape, to keep to; default every face picked, none for the whole body), name? → operation, project. machining.operation.add with kind morphed_spiral"),
    CommandSpec::new("machining.project_curves", "Project", solidcraft_engine::checked!("machining.project_curves", ops::new_project_curves))
        .icon("project")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), edges? ([{body, index}]), faces? (flat faces, for all their edges); default every edge and face picked, name? → operation, project. machining.operation.add with kind project_curves"),
    CommandSpec::new("machining.blend", "Blend", solidcraft_engine::checked!("machining.blend", ops::new_blend))
        .icon("blend")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), edges? ([{body, index}] of the two curves), faces? (to keep to); default every edge and face picked, name? → operation, project. machining.operation.add with kind blend"),
    CommandSpec::new("machining.morph", "Morph", solidcraft_engine::checked!("machining.morph", ops::new_morph))
        .icon("morph")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), edges? ([{body, index}] of the two curves), faces? (to keep to); default every edge and face picked, name? → operation, project. machining.operation.add with kind morph"),
    CommandSpec::new("machining.flow", "Flow", solidcraft_engine::checked!("machining.flow", ops::new_flow))
        .icon("iso_analysis")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}]; default every face picked), name? → operation, project. machining.operation.add with kind flow"),
    CommandSpec::new("machining.geodesic", "Geodesic", solidcraft_engine::checked!("machining.geodesic", ops::new_geodesic))
        .icon("sphere")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), edges? ([{body, index}] to spread out from; none for the boundary), faces? (to keep to); default every edge and face picked, name? → operation, project. machining.operation.add with kind geodesic"),
    CommandSpec::new("machining.corner", "Corner", solidcraft_engine::checked!("machining.corner", ops::new_corner))
        .icon("corner_join")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&NEW_OPERATION_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("setup? (id; default the last), tool? (library tool id; default the first that suits), faces? ([{body, index}] of any shape, to keep to; default every face picked, none for the whole body), name? → operation, project. machining.operation.add with kind corner"),
    CommandSpec::new("machining.operation.edit", "Edit Operation", solidcraft_engine::checked!("machining.operation.edit", ops::edit))
        .icon("edit")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&OPERATION_EDIT_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("operation (id), name?, visible? (draw its toolpath), tool? (library tool id, copied in), tool_changes? (to the operation's own copy, as machining.tools.edit takes them), face?, side?, direction?, bottom_offset?, stock_to_leave?, clearance?, tabs? ({count?, width?, height?, shape?}), faces?, edges?, options? (the kind's own settings by name), peck? (drill), load? (adaptive), level_depth? (adaptive), stepdown? ({mode?: auto|passes|depth, passes?, depth?}), finishing?, leads?, linking? (as machining.operation.add) → operation, project"),
    CommandSpec::new("machining.operation.remove", "Remove Operation", solidcraft_engine::checked!("machining.operation.remove", ops::remove))
        .icon("delete")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&OPERATION_REMOVE_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("operation (id) → operation, project"),
    CommandSpec::new("machining.operation.move", "Move Operation", solidcraft_engine::checked!("machining.operation.move", ops::move_to))
        .icon("list")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&OPERATION_MOVE_CONTRACT)
        .output(output_schema_for::<ops::OperationChanged>)
        .params("operation (id), index (its new place in the setup's run order, 0 first; past the end means last) → operation, project. Operations post and simulate in this order"),
    CommandSpec::new("machining.alike", "Faces Alike", solidcraft_engine::checked!("machining.alike", ops::alike))
        .icon("inspect")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&ALIKE_CONTRACT)
        .output(output_schema_for::<ops::AlikeReport>)
        .params(
            "kind (an operation kind), faces ([{body, index}]), setup? (id: one flipped over looks from below) → faces: those, then what is like them on the same body, as an operation with \
             `alike` cuts: every flat face on the same plane, or every hole (or boss) of the same diameter; not what something stands over",
        ),
    CommandSpec::new("machining.outlines", "Face Outlines", solidcraft_engine::checked!("machining.outlines", ops::outlines))
        .icon("inspect")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&OUTLINES_CONTRACT)
        .output(output_schema_for::<ops::OutlinesReport>)
        .params(
            "setup (id), faces ([{body, index}], flat) → flipped, outlines ([{z, vertices: [{x, y, bulge}]}]): each face's outer outline, which a contour goes round, \
             in the setup's own coordinates (flipped: the design's x, -y, -z)",
        ),
    CommandSpec::new("machining.toolpath", "Toolpath", solidcraft_engine::checked!("machining.toolpath", ops::toolpath))
        .icon("inspect")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&TOOLPATH_CONTRACT)
        .output(output_schema_for::<ops::ToolpathReport>)
        .params(
            "operation (id), moves? (bool: every G0/G1/G2/G3 move too) → passes, cut_length, rapid_length (mm), minutes (estimate), too_close?, \
             preview (strokes {rapid, points} in design coordinates), moves?. Worked out from the model as it is now",
        ),
    CommandSpec::new("machining.post", "Post for GRBL", solidcraft_engine::checked!("machining.post", post::post))
        .icon("export")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&POST_CONTRACT)
        .output(output_schema_for::<post::PostReport>)
        .params(
            "setup (id), path? (file to write; default `<design>-<setup>.nc` beside the saved design), text? (also return the program) \
             → file, lines, operations, parts, too_close?, tool_changes, minutes, text?. An array's every part is cut, each operation on all of them before the next. G-code for GRBL 1.1f in the setup's work coordinates: \
             no M6 (a new cutter pauses with M0), no canned cycles, G2/G3 arcs",
        ),
    CommandSpec::new("machining.simulate", "Simulate", solidcraft_engine::checked!("machining.simulate", simulate::simulate))
        .icon("play")
        .read_only()
        .noundo()
        .doc_only()
        .contract(&SIMULATE_CONTRACT)
        .output(output_schema_for::<simulate::SimulateReport>)
        .params(
            "setup (id), minutes? (into the program; default the end), cells? (height-map columns, default about a million), \
             side? (columns along the returned map's longer side, default 160, at most 1000), check? (bool), problems? (bool) → minutes, total_minutes, flipped (everything below is then in the design turned half round X: Y and Z negated), operation, \
             operation_name, position (tip), tool (the operation's), tool_radius, removed, stock_volume (mm³), stock_top, stock_bottom, \
             too_close? (why parts laid out this close would be cut into), warnings ({kind: rapid_into_stock|above_flutes, operation, at, depth, minutes, text}), warning_count, detail (mm), \
             heights ({x0, y0, cell, nx, ny, z: row by row}), check (when check: true; {class: one per heights column, \
             0 no part, 1 as designed, 2 gouge, 3 stock left; part_area, gouge_area, left_area (mm²), gouge_depth, left_depth, \
             tolerance (mm)}), problems (when problems: true; the whole program's, as warnings plus kind gouge, each at the minutes it \
             starts). Replays the posted program against the stock (of an array, the first part and the stock round it); check compares it with the design's shown bodies, \
             read with exact rays straight down",
        ),
];

/// `machining.project` takes nothing.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectParams {}

/// `machining.save` takes nothing.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveParams {}

/// `machining.setup.add`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetupAddParams {
    /// The setup's name; blank or missing gives "<body>_Setup N".
    #[serde(default)]
    pub name: Option<String>,
    /// The body it cuts, by name. Missing: every body together, as one part.
    #[serde(default)]
    pub body: Option<String>,
}

/// A box as commands report it (mm).
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct BoxReport {
    pub min: [f64; 3],
    pub max: [f64; 3],
    pub size: [f64; 3],
}

impl From<Bounds> for BoxReport {
    fn from(b: Bounds) -> Self {
        BoxReport { min: b.min, max: b.max, size: b.size() }
    }
}

/// `machining.setup.edit`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetupEditParams {
    pub setup: u32,
    /// Whether the view draws its stock and toolpaths. A hidden one still cuts, posts and simulates.
    #[serde(default)]
    pub visible: Option<bool>,
    #[serde(default)]
    pub name: Option<String>,
    /// `{mode: "from_model", side, top, bottom}` or `{mode: "fixed", x, y, z}` (mm).
    #[serde(default)]
    pub stock: Option<Value>,
    /// Copies of the part cut from the same stock: `{mode: "single"}`, `{mode: "count", columns, rows,
    /// spacing_x, spacing_y}` or `{mode: "fill", spacing_x, spacing_y}` (mm).
    #[serde(default)]
    pub array: Option<Value>,
    /// The body whose box is the stock, by name; `""` goes back to `stock`. Giving `stock` alone does too.
    #[serde(default)]
    pub stock_body: Option<String>,
    /// `{name?, comment?, work_offset? (54 to 59)}`: the posted program.
    #[serde(default)]
    pub program: Option<Value>,
    /// `{from?, corner?, height?, point?, turn?, flip?}`; `flip`: the machine's Z+ is the design's Z-, to
    /// cut the part's underside (stock, copies and heights are then as the part lies upside down).
    #[serde(default)]
    pub origin: Option<Value>,
}

/// `machining.setup.remove`'s parameters.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetupRemoveParams {
    pub setup: u32,
}

/// A setup as commands report it.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SetupReport {
    pub id: u32,
    pub name: String,
    /// The body it cuts; missing for every body together.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// The box of the part it cuts, before any copies.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part_box: Option<BoxReport>,
    /// How copies of the part are laid out: `{mode: "single"}`, `{mode: "count", …}` or `{mode: "fill", …}`.
    #[schemars(with = "Value")]
    pub array: Array,
    /// The columns and rows laid out; missing when the stock can't be placed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<LayoutReport>,
    /// How the stock is sized: `{mode: "model_box"}`, `{mode: "offset", x_minus, …}`, `{mode: "from_model", side, top, bottom}` or `{mode: "fixed", x, y, z, place}` (mm).
    #[schemars(with = "Value")]
    pub stock: Stock,
    /// Where the machine is zeroed and how its axes run: `{from, corner, height, point, turn, flip}`.
    #[schemars(with = "Value")]
    pub origin: WorkOrigin,
    /// The body whose box is the stock; `stock` is then that box as a fixed size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stock_body: Option<String>,
    /// What the posted program is called, says and runs in: `{name, comment, work_offset}`.
    #[schemars(with = "Value")]
    pub program: ProgramOptions,
    /// The stock's box in design coordinates; missing when it can't be placed (see `problem`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stock_box: Option<BoxReport>,
    /// The work zero in design coordinates.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin_point: Option<[f64; 3]>,
    /// Why the stock can't be placed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The view leaves out its stock and toolpaths.
    pub hidden: bool,
    /// Its operations, in cutting order, each with its tool copy.
    #[schemars(with = "Vec<Value>")]
    pub operations: Vec<Operation>,
}

/// The parts in a setup's stock.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct LayoutReport {
    /// Along X+, the part itself first.
    pub columns: u32,
    /// Along Y+ (Y- in a flipped setup), the part itself first.
    pub rows: u32,
    /// Columns times rows.
    pub parts: u32,
    /// From one column, and one row, to the next (mm).
    pub step: [f64; 2],
}

/// The project as commands report it.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ProjectReport {
    pub setups: Vec<SetupReport>,
    /// The box of the design's bodies; missing when it has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_box: Option<BoxReport>,
    /// The sidecar file the project is kept in; missing until the design is saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidecar: Option<String>,
    /// The sidecar holds every change.
    pub saved: bool,
}

/// What `machining.setup.add` and `machining.setup.edit` return.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SetupChanged {
    pub setup: u32,
    pub project: ProjectReport,
}

/// What `machining.setup.remove` returns.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SetupRemoved {
    pub removed: u32,
    pub project: ProjectReport,
}

/// The boxes of the design's bodies, as `inspect.measure` gives them from exact geometry.
#[derive(Debug, Clone, Default)]
pub struct Parts {
    /// Every body's box, joined; `None` when there are none or they can't be measured.
    pub all: Option<Bounds>,
    by_name: std::collections::BTreeMap<String, Bounds>,
}

impl Parts {
    /// The box of what `setup` cuts: its body's, or every body's. Refused when its body is gone.
    pub fn part(&self, setup: &Setup) -> std::result::Result<Option<Bounds>, String> {
        match &setup.body {
            None => Ok(self.all),
            Some(name) => self.body(name).map(Some),
        }
    }

    /// The box of the body called `name`.
    pub fn body(&self, name: &str) -> std::result::Result<Bounds, String> {
        self.by_name.get(name).copied().ok_or_else(|| format!("the design has no body called {name} that can be measured"))
    }

    /// The setup's parts laid out in its stock, in the setup's own coordinates.
    pub fn layout(&self, setup: &Setup) -> std::result::Result<Layout, String> {
        let part = self.part(setup)?.map(|p| p.turned_over(setup.origin.flip));
        setup.array.layout(&self.stock(setup)?, part).map_err(|e| e.to_string())
    }

    /// The setup's stock: its own, or the box of the body it is taken from, as a fixed size with
    /// the part where it is in it.
    pub fn stock(&self, setup: &Setup) -> std::result::Result<Stock, String> {
        let Some(name) = &setup.stock_body else { return Ok(setup.stock) };
        let blank = self.body(name)?;
        let part = self.part(setup)?.unwrap_or(blank);
        let flip = setup.origin.flip;
        Stock::around(&part.turned_over(flip), &blank.turned_over(flip)).map_err(|e| e.to_string())
    }
}

/// The report of a project kept in `entry`, with each stock placed around its part.
pub fn report(entry: &store::Entry, parts: &Parts) -> ProjectReport {
    let setups = entry
        .project
        .setups
        .iter()
        .map(|s| {
            let (stock_box, origin_point, layout, problem) = match parts.layout(s) {
                Ok(l) => {
                    let layout = LayoutReport { columns: l.columns, rows: l.rows, parts: l.parts(), step: l.step() };
                    let flip = s.origin.flip;
                    let zero = turned_over(s.origin.point(&l.stock, l.part), flip);
                    (Some(BoxReport::from(l.stock.turned_over(flip))), Some(zero), Some(layout), None)
                }
                Err(e) => (None, None, None, Some(e)),
            };
            SetupReport {
                id: s.id,
                name: s.name.clone(),
                body: s.body.clone(),
                part_box: parts.part(s).ok().flatten().map(BoxReport::from),
                array: s.array,
                layout,
                stock: parts.stock(s).unwrap_or(s.stock),
                stock_body: s.stock_body.clone(),
                program: s.program.clone(),
                origin: s.origin,
                stock_box,
                origin_point,
                problem,
                hidden: s.hidden,
                operations: s.operations.clone(),
            }
        })
        .collect();
    ProjectReport {
        setups,
        model_box: parts.all.map(BoxReport::from),
        sidecar: entry.sidecar.as_ref().map(|p| p.display().to_string()),
        saved: !entry.dirty,
    }
}

/// Measures every body in the design. Bodies that can't be measured are left out.
pub fn parts(s: &mut Session) -> Parts {
    let Ok(measured) = s.execute("inspect.measure", &serde_json::json!({})) else {
        return Parts::default();
    };
    let mut out = Parts::default();
    collect_boxes(&measured, &mut out.all, 0);
    for body in measured.get("bodies").and_then(Value::as_array).into_iter().flatten() {
        if let (Some(name), Some(b)) = (body.get("name").and_then(Value::as_str), body.get("bbox").and_then(read_box)) {
            out.by_name.insert(name.to_string(), b);
        }
    }
    out
}

/// Every `bbox: {min, max}` in a measurement, joined. Depth-limited: the reply is ours, but a
/// recursion that could run away has no place here.
fn collect_boxes(v: &Value, found: &mut Option<Bounds>, depth: usize) {
    if depth > 16 {
        return;
    }
    match v {
        Value::Object(map) => {
            if let Some(b) = map.get("bbox").and_then(read_box) {
                *found = Some(found.map_or(b, |f| f.union(b)));
            }
            for (k, child) in map {
                if k != "bbox" {
                    collect_boxes(child, found, depth + 1);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|c| collect_boxes(c, found, depth + 1)),
        _ => {}
    }
}

fn read_box(v: &Value) -> Option<Bounds> {
    let corner = |k: &str| -> Option<[f64; 3]> {
        let a = v.get(k)?.as_array()?;
        Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?])
    };
    Bounds::new(corner("min")?, corner("max")?)
}

pub(crate) fn reply<T: Serialize>(cmd: &str, value: T) -> Result<Value> {
    serde_json::to_value(value).map_err(|e| bad(cmd, e.to_string()))
}

/// A required setup id.
fn setup_id(cmd: &str, p: &Value) -> Result<u32> {
    p.get("setup").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).ok_or_else(|| bad(cmd, "`setup` must be a setup id"))
}

/// An optional typed field, read with serde; a wrong shape is refused with serde's reason.
fn field<T: serde::de::DeserializeOwned>(cmd: &str, p: &Value, key: &str) -> Result<Option<T>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => serde_json::from_value(v.clone()).map(Some).map_err(|e| bad(cmd, format!("`{key}`: {e}"))),
    }
}

fn project(s: &mut Session, _p: &Value) -> Result<Value> {
    let parts = parts(s);
    let r = store::with(s, "machining.project", |entry| Ok(report(entry, &parts)))?;
    reply("machining.project", r)
}

fn save(s: &mut Session, _p: &Value) -> Result<Value> {
    const CMD: &str = "machining.save";
    let parts = parts(s);
    let r = store::with(s, CMD, |entry| {
        if entry.sidecar.is_none() {
            return Err(bad(CMD, "save the design first: the machining project is kept beside it"));
        }
        store::write(entry, CMD)?;
        Ok(report(entry, &parts))
    })?;
    reply(CMD, r)
}

fn setup_add(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.setup.add";
    let name: Option<String> = field(CMD, p, "name")?;
    let body: Option<String> = field(CMD, p, "body")?;
    let parts = parts(s);
    if let Some(body) = &body {
        parts.body(body).map_err(|e| bad(CMD, e))?;
    }
    let (setup, entry) =
        store::edit(s, CMD, |project: &mut Project| project.add_setup(name.as_deref(), body.as_deref()).map_err(|e| bad(CMD, e.to_string())))?;
    reply(CMD, SetupChanged { setup, project: report(&entry, &parts) })
}

fn setup_edit(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.setup.edit";
    let setup = setup_id(CMD, p)?;
    let name: Option<String> = field(CMD, p, "name")?;
    let stock: Option<Stock> = field(CMD, p, "stock")?;
    let origin: Option<WorkOrigin> = field(CMD, p, "origin")?;
    let array: Option<Array> = field(CMD, p, "array")?;
    let stock_body: Option<String> = field(CMD, p, "stock_body")?;
    let program: Option<ProgramOptions> = field(CMD, p, "program")?;
    let visible: Option<bool> = field(CMD, p, "visible")?;
    let parts = parts(s);
    let ((), entry) = store::edit(s, CMD, |project: &mut Project| {
        project.edit_setup(setup, name.as_deref(), stock, array, origin).map_err(|e| bad(CMD, e.to_string()))?;
        if let Some(body) = &stock_body {
            if project.setup(setup).is_some_and(|s| s.body.as_ref() == Some(body)) {
                return Err(bad(CMD, "the part's own body can't be its stock"));
            }
            project.set_stock_body(setup, Some(body.clone()).filter(|b| !b.is_empty())).map_err(|e| bad(CMD, e.to_string()))?;
        }
        if let Some(program) = &program {
            project.set_program(setup, program.clone()).map_err(|e| bad(CMD, e.to_string()))?;
        }
        if let Some(visible) = visible {
            project.show_setup(setup, visible).map_err(|e| bad(CMD, e.to_string()))?;
        }
        // A stock that can't hold the parts (a fixed block too small) is refused, changing nothing.
        if (stock.is_some() || array.is_some() || stock_body.is_some())
            && let Some(changed) = project.setup(setup)
            && parts.part(changed).is_ok_and(|p| p.is_some())
        {
            parts.layout(changed).map_err(|e| bad(CMD, e))?;
        }
        Ok(())
    })?;
    reply(CMD, SetupChanged { setup, project: report(&entry, &parts) })
}

fn setup_remove(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "machining.setup.remove";
    let setup = setup_id(CMD, p)?;
    let parts = parts(s);
    let ((), entry) = store::edit(s, CMD, |project: &mut Project| project.remove_setup(setup).map_err(|e| bad(CMD, e.to_string())))?;
    reply(CMD, SetupRemoved { removed: setup, project: report(&entry, &parts) })
}
