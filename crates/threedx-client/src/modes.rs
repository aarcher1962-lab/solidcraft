//! Telling 3Dconnexion's driver (3DxWare) which mode the app is in, on Windows.
//!
//! The driver keeps one set of key assignments for each *command set* an app names, and switches
//! to a set when the app says it is the active one. So the numbered keys of a SpaceMouse
//! Enterprise can do other things in a sketch than in the model, and its display shows what they
//! do now. The keys are assigned in 3Dconnexion Settings, from the commands the app lists here; a
//! key press comes back as the id of its command.
//!
//! The driver's Navigation Library (`TDxNavLib.dll`) is loaded from the Windows system folder when
//! it is there, never bundled. Its interface was taken from 3Dconnexion's own MIT-licensed
//! `pynavlib`; the declarations here are our own. The library is told nothing about the view, so
//! it never moves it: the cap is still read as before.

use crate::Error;

/// A command a key can be given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    /// What comes back when its key is pressed.
    pub id: String,
    /// What 3Dconnexion Settings and the device's display show.
    pub label: String,
}

/// Commands listed together under one heading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Category {
    pub label: String,
    pub commands: Vec<Command>,
}

/// The commands of one mode. The driver keeps the keys' assignments under `id`, so it must stay
/// the same from one version to the next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSet {
    pub id: String,
    pub label: String,
    pub categories: Vec<Category>,
}

/// The longest command id taken from the driver, in bytes.
#[cfg(any(all(target_os = "windows", target_pointer_width = "64"), test))]
pub(crate) const MAX_ID_BYTES: usize = 256;

/// The command id in what the driver passed: its bytes up to a NUL. Nothing for a released key
/// (an empty id), or for bytes that are no id.
#[cfg(any(all(target_os = "windows", target_pointer_width = "64"), test))]
pub(crate) fn command_id(bytes: &[u8]) -> Option<&str> {
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    let id = std::str::from_utf8(bytes.get(..end.min(MAX_ID_BYTES))?).ok()?;
    (!id.is_empty() && end <= MAX_ID_BYTES).then_some(id)
}

/// The driver's side of the app's mode, from [`Modes::start`] until it is dropped.
pub struct Modes {
    #[cfg(all(target_os = "windows", target_pointer_width = "64"))]
    worker: crate::windows::Worker,
}

impl Modes {
    /// Starts telling the driver about `sets`, on a thread of its own, which waits for the driver
    /// when it is not running. `run` is called, on a thread of the driver's, with the id of the
    /// command whose key was pressed. `name` is how the driver lists the app. One at a time.
    pub fn start(name: &str, sets: Vec<CommandSet>, run: impl Fn(&str) + Send + Sync + 'static) -> Result<Self, Error> {
        #[cfg(all(target_os = "windows", target_pointer_width = "64"))]
        {
            Ok(Self { worker: crate::windows::Worker::start(name, sets, Box::new(run))? })
        }
        #[cfg(not(all(target_os = "windows", target_pointer_width = "64")))]
        {
            let _ = (name, sets, run);
            Err(Error::Unsupported)
        }
    }

    /// The app is now in the mode of the set `id`. Returns at once.
    pub fn show(&self, id: &str) {
        #[cfg(all(target_os = "windows", target_pointer_width = "64"))]
        self.worker.show(id);
        #[cfg(not(all(target_os = "windows", target_pointer_width = "64")))]
        let _ = id;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_id_ends_at_the_first_nul_and_a_release_is_none() {
        assert_eq!(command_id(b"sketch.line\0rest"), Some("sketch.line"));
        assert_eq!(command_id(b"sketch.line"), Some("sketch.line"));
        assert_eq!(command_id(b"\0"), None, "a key let go");
        assert_eq!(command_id(b""), None);
        assert_eq!(command_id(&[0xff, 0xfe, 0]), None, "not text");
        assert_eq!(command_id(&[b'a'; MAX_ID_BYTES]).map(str::len), Some(MAX_ID_BYTES));
        assert_eq!(command_id(&[b'a'; MAX_ID_BYTES + 1]), None, "too long to be one of ours");
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn other_systems_say_so() {
        assert_eq!(Modes::start("SolidCraft", Vec::new(), |_| {}).err(), Some(Error::Unsupported));
    }
}
