//! Where our files are and how they are written.

use std::path::{Path, PathBuf};

/// A file in %AppData%\Barabashka.
pub fn data(name: &str) -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("Barabashka").join(name))
}

/// Writes beside, then renames: a crash never leaves half a file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, bytes)?;
    std::fs::rename(temp, path)
}

/// True for a file that is there but doesn't read as `T`: it is the user's to repair, not ours to
/// overwrite.
pub fn unreadable<T: serde::de::DeserializeOwned>(path: &Path) -> bool {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<T>(&bytes).is_err(),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}
