//! Reading and writing `activity.json`.

use std::io;
use std::path::{Path, PathBuf};

use super::{ActivityStore, VERSION};
use crate::storage::atomic_write_private;

/// What was found on disk.
#[derive(Debug, PartialEq, Eq)]
pub enum Loaded {
    Missing,
    Store(Box<ActivityStore>),
    /// The file could not be parsed and was renamed to the returned path.
    SetAside(PathBuf),
}

/// Reads the store. An unreadable file is renamed, never overwritten.
///
/// An error means the file must not be written: it could not be read or renamed, or it was
/// written by a newer version of Orbit.
pub fn load(path: &Path) -> io::Result<Loaded> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Loaded::Missing),
        Err(err) => return Err(err),
    };
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
        if value["version"].as_u64() > Some(u64::from(VERSION)) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "activity file was written by a newer version",
            ));
        }
    }
    match serde_json::from_slice::<ActivityStore>(&bytes) {
        Ok(store) if store.version == VERSION => Ok(Loaded::Store(Box::new(store))),
        _ => set_aside(path).map(Loaded::SetAside),
    }
}

/// Renames to `activity.json.bad`, or `.bad.1`, `.bad.2`... without replacing an older one.
fn set_aside(path: &Path) -> io::Result<PathBuf> {
    let base = format!("{}.bad", path.to_string_lossy());
    let mut target = PathBuf::from(&base);
    let mut n = 0u32;
    while target.exists() {
        n += 1;
        target = PathBuf::from(format!("{base}.{n}"));
    }
    std::fs::rename(path, &target)?;
    Ok(target)
}

/// Writes atomically, readable only by the owner.
pub fn save(path: &Path, store: &ActivityStore) -> io::Result<()> {
    let bytes =
        serde_json::to_vec(store).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    atomic_write_private(path, &bytes)
}
