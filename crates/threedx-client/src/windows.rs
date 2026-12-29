//! The driver's Navigation Library on Windows, called through function pointers from
//! `LoadLibraryExW`.
//!
//! No safe API exists for this, hence the `unsafe_code` allowance for the whole module. The unsafe
//! parts are small: the C declarations, the lookups, the calls and the one callback, which copies
//! the command id the driver hands it.

#![allow(unsafe_code)]

use std::ffi::{CStr, CString, c_char, c_long, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{null, null_mut};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};

use crate::Error;
use crate::modes::{CommandSet, command_id};

/// How long to wait before looking for the driver again when it did not answer.
const RETRY: Duration = Duration::from_secs(10);

/// The property types used here, by the library's numbers.
const TYPE_BOOL: i32 = 1;
const TYPE_STRING: i32 = 8;
const TYPE_ACTION_NODE: i32 = 9;
const TYPE_CONST_STRING: i32 = 13;

const NODE_SET: i32 = 0;
const NODE_CATEGORY: i32 = 1;
const NODE_COMMAND: i32 = 2;

const ACTIVE: &CStr = c"active";
const ACTIVE_SET: &CStr = c"commands.activeSet";
const ACTIVE_COMMAND: &CStr = c"commands.activeCommand";
const COMMANDS: &CStr = c"commands.tree";

/// A property's value: its type, then a union as large as a matrix of 16 doubles. A bool, a
/// pointer and a string's pointer are in the union's first eight bytes, a string's length in the
/// next eight.
#[repr(C)]
struct Value {
    kind: i32,
    data: [u64; 16],
}

/// One entry of a command tree: a set, a category or a command.
#[repr(C)]
struct Node {
    size: u32,
    kind: i32,
    next: *const Node,
    children: *const Node,
    id: *const c_char,
    label: *const c_char,
    description: *const c_char,
}

type Get = extern "C" fn(u64, *const c_char, *mut Value) -> c_long;
type Set = extern "C" fn(u64, *const c_char, *const Value) -> c_long;

#[repr(C)]
struct Accessor {
    name: *const c_char,
    get: Option<Get>,
    set: Option<Set>,
    param: u64,
}

#[repr(C)]
struct CreateOptions {
    size: u32,
    /// The callback comes on a thread of the library's own.
    multi_threaded: bool,
    options: i32,
}

// What `pynavlib`'s own debug information says of each.
const _: () = {
    assert!(size_of::<Value>() == 136 && std::mem::offset_of!(Value, data) == 8);
    assert!(size_of::<Node>() == 48 && std::mem::offset_of!(Node, next) == 8);
    assert!(size_of::<Accessor>() == 32);
    assert!(size_of::<CreateOptions>() == 12 && std::mem::offset_of!(CreateOptions, options) == 8);
};

type Create = unsafe extern "C" fn(*mut u64, *const c_char, *const Accessor, usize, *const CreateOptions) -> c_long;
type Write = unsafe extern "C" fn(u64, *const c_char, *const Value) -> c_long;
type Close = unsafe extern "C" fn(u64) -> c_long;

type Run = Box<dyn Fn(&str) + Send + Sync>;

/// What a pressed key calls, while there is a [`Worker`].
static RUN: Mutex<Option<Arc<Run>>> = Mutex::new(None);

/// The driver sets `commands.activeCommand` when a key with one of our commands is pressed, and
/// clears it when the key is let go.
extern "C" fn on_command(_param: u64, _name: *const c_char, value: *const Value) -> c_long {
    // A panic must not unwind into the driver's C code.
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if value.is_null() {
            return;
        }
        // SAFETY: the library passes a value that is valid for the duration of the call.
        let (kind, [text, length, ..]) = unsafe { ((*value).kind, (*value).data) };
        let text = std::ptr::with_exposed_provenance::<u8>(text as usize);
        if !matches!(kind, TYPE_STRING | TYPE_CONST_STRING) || text.is_null() {
            return;
        }
        let mut bytes = Vec::new();
        for at in 0..usize::try_from(length).unwrap_or(0).min(crate::modes::MAX_ID_BYTES + 1) {
            // SAFETY: a string is `length` bytes long, and a NUL ends it before that.
            let byte = unsafe { text.add(at).read() };
            if byte == 0 {
                break;
            }
            bytes.push(byte);
        }
        let run = RUN.lock().ok().and_then(|run| run.clone());
        if let (Some(id), Some(run)) = (command_id(&bytes), run) {
            run(id);
        }
    }));
    0
}

#[derive(Clone, Copy)]
struct Library {
    create: Create,
    write: Write,
    close: Close,
}

impl Library {
    /// The library, from the Windows system folder and nowhere else: the driver installs it there.
    /// It stays loaded for as long as the app runs.
    fn load() -> Result<Self, Error> {
        let name: Vec<u16> = "TDxNavLib.dll".encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `name` is NUL-terminated and outlives the call.
        let module = unsafe { LoadLibraryExW(name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            return Err(Error::NotInstalled);
        }
        let (create, write, close) = (symbol(module, c"NlCreate")?, symbol(module, c"NlWriteValue")?, symbol(module, c"NlClose")?);
        // SAFETY: the library declares these functions with exactly these signatures.
        Ok(unsafe {
            Self {
                create: std::mem::transmute::<*const c_void, Create>(create),
                write: std::mem::transmute::<*const c_void, Write>(write),
                close: std::mem::transmute::<*const c_void, Close>(close),
            }
        })
    }
}

fn symbol(module: HMODULE, name: &'static CStr) -> Result<*const c_void, Error> {
    // SAFETY: `module` is a loaded library and `name` is NUL-terminated.
    let found = unsafe { GetProcAddress(module, name.as_ptr().cast()) };
    found.map(|found| found as *const c_void).ok_or(Error::MissingSymbol(name.to_str().unwrap_or_default()))
}

/// Text for the library: without the NULs that would end it early.
fn text(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

/// One command set as the library reads it. The nodes point at each other and at the texts, so all
/// are kept together; moving the vectors does not move what they hold.
struct Tree {
    _texts: Vec<CString>,
    _commands: Vec<Vec<Node>>,
    _categories: Vec<Node>,
    set: Box<Node>,
}

fn node(kind: i32, children: *const Node, id: &CStr, label: &CStr) -> Node {
    Node { size: size_of::<Node>() as u32, kind, next: null(), children, id: id.as_ptr(), label: label.as_ptr(), description: null() }
}

/// Makes each node's `next` the one after it.
fn chain(nodes: &mut [Node]) {
    let first = nodes.as_ptr();
    let last = nodes.len().saturating_sub(1);
    for (at, node) in nodes.iter_mut().enumerate() {
        node.next = if at < last { first.wrapping_add(at + 1) } else { null() };
    }
}

impl Tree {
    fn new(set: &CommandSet) -> Self {
        let mut texts = Vec::new();
        let mut keep = |value: &str| -> *const c_char {
            let value = text(value);
            // The text's own bytes stay where they are when the CString moves.
            let at = value.as_ptr();
            texts.push(value);
            at
        };
        let empty = c"";
        let named = |kind, children, id, label| Node { id, label, ..node(kind, children, empty, empty) };
        let mut commands: Vec<Vec<Node>> = Vec::new();
        let mut categories: Vec<Node> = Vec::new();
        for category in set.categories.iter().filter(|category| !category.commands.is_empty()) {
            let mut nodes: Vec<Node> =
                category.commands.iter().map(|command| named(NODE_COMMAND, null(), keep(&command.id), keep(&command.label))).collect();
            chain(&mut nodes);
            categories.push(named(NODE_CATEGORY, nodes.as_ptr(), keep(&format!("{}.{}", set.id, category.label)), keep(&category.label)));
            commands.push(nodes);
        }
        chain(&mut categories);
        let children = if categories.is_empty() { null() } else { categories.as_ptr() };
        let set = Box::new(named(NODE_SET, children, keep(&set.id), keep(&set.label)));
        Self { _texts: texts, _commands: commands, _categories: categories, set }
    }
}

/// An open connection to the driver.
struct Connection {
    library: Library,
    handle: u64,
    _name: CString,
    _accessors: Box<[Accessor]>,
    _trees: Vec<Tree>,
}

impl Connection {
    /// Connects and hands the driver the command sets. The library's error code when it refuses,
    /// as it does while the driver is not running.
    fn open(library: Library, name: &str, sets: &[CommandSet]) -> Result<Self, c_long> {
        let name = text(name);
        let accessors: Box<[Accessor]> = Box::new([Accessor { name: ACTIVE_COMMAND.as_ptr(), get: None, set: Some(on_command), param: 0 }]);
        let options = CreateOptions { size: size_of::<CreateOptions>() as u32, multi_threaded: true, options: 0 };
        let mut handle = 0;
        // SAFETY: every pointer is valid for the call, and what the library may keep (the name and
        // the accessors) lives as long as the connection.
        let code = unsafe { (library.create)(&mut handle, name.as_ptr(), accessors.as_ptr(), accessors.len(), &options) };
        if code != 0 {
            return Err(code);
        }
        // From here on, dropping it closes the connection.
        let connection = Self { library, handle, _name: name, _accessors: accessors, _trees: sets.iter().map(Tree::new).collect() };
        for tree in &connection._trees {
            connection.write(COMMANDS, TYPE_ACTION_NODE, std::ptr::from_ref::<Node>(&tree.set).expose_provenance() as u64, 0)?;
        }
        connection.write(ACTIVE, TYPE_BOOL, 1, 0)?;
        Ok(connection)
    }

    fn write(&self, name: &CStr, kind: i32, first: u64, second: u64) -> Result<(), c_long> {
        let mut data = [0; 16];
        [data[0], data[1]] = [first, second];
        let value = Value { kind, data };
        // SAFETY: the handle is open, and `value` and what it points to outlive the call.
        let code = unsafe { (self.library.write)(self.handle, name.as_ptr(), &value) };
        if code == 0 { Ok(()) } else { Err(code) }
    }

    /// Says which command set is the active one.
    fn show(&self, set: &str) -> Result<(), c_long> {
        let set = text(set);
        let length = set.as_bytes_with_nul().len() as u64;
        self.write(ACTIVE_SET, TYPE_CONST_STRING, set.as_ptr().expose_provenance() as u64, length)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: the handle is open, and closed only here.
        unsafe { (self.library.close)(self.handle) };
    }
}

/// The thread that talks to the driver. It ends when this is dropped.
pub struct Worker {
    modes: Sender<String>,
}

impl Worker {
    pub fn start(name: &str, sets: Vec<CommandSet>, run: Run) -> Result<Self, Error> {
        let library = Library::load()?;
        if let Ok(mut slot) = RUN.lock() {
            *slot = Some(Arc::new(run));
        }
        let (modes, said) = channel();
        let name = name.to_owned();
        std::thread::Builder::new()
            .name("3dx-modes".into())
            .spawn(move || talk(library, &name, &sets, &said))
            .map_err(|error| Error::Thread(error.to_string()))?;
        Ok(Self { modes })
    }

    pub fn show(&self, id: &str) {
        let _ = self.modes.send(id.to_owned());
    }
}

/// Keeps the driver told of the last mode said, connecting again when it went away.
fn talk(library: Library, name: &str, sets: &[CommandSet], said: &Receiver<String>) {
    let mut connection: Option<Connection> = None;
    let mut mode: Option<String> = None;
    loop {
        match said.recv_timeout(RETRY) {
            Ok(id) => mode = Some(said.try_iter().last().unwrap_or(id)),
            // Said and connected: nothing to do until the next mode.
            Err(RecvTimeoutError::Timeout) if connection.is_some() => continue,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let Some(mode) = &mode else { continue };
        if connection.as_ref().is_some_and(|connection| connection.show(mode).is_ok()) {
            continue;
        }
        // Close the old one before opening another.
        drop(connection.take());
        connection = Connection::open(library, name, sets).ok().filter(|connection| connection.show(mode).is_ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::{Category, Command};

    /// The tree is chained as the library walks it: the set's categories, and each one's commands.
    #[test]
    fn a_command_tree_reads_back_as_it_was_given() {
        let command = |id: &str| Command { id: id.into(), label: id.to_uppercase() };
        let set = CommandSet {
            id: "sketch".into(),
            label: "Sketch".into(),
            categories: vec![
                Category { label: "Draw".into(), commands: vec![command("a"), command("b\0c")] },
                Category { label: "Empty".into(), commands: Vec::new() },
                Category { label: "Edit".into(), commands: vec![command("d")] },
            ],
        };
        let tree = Tree::new(&set);
        let mut seen = Vec::new();
        // SAFETY: the tree owns every node and text it points to.
        unsafe {
            let id = |node: *const Node| CStr::from_ptr((*node).id).to_str().unwrap().to_owned();
            let mut category = tree.set.children;
            while !category.is_null() {
                let mut command = (*category).children;
                while !command.is_null() {
                    seen.push((id(category), id(command)));
                    command = (*command).next;
                }
                category = (*category).next;
            }
        }
        let want = [("sketch.Draw", "a"), ("sketch.Draw", "bc"), ("sketch.Edit", "d")].map(|(a, b)| (a.to_owned(), b.to_owned()));
        assert_eq!(seen, want);
    }
}
