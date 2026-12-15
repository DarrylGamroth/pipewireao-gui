//! Small, local presentation catalogs shared by the desktop and terminal hosts.

use pipewireao_gui::workspace::arrange::{MAX_LAYOUT_BYTES, SavedLayouts};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};

/// A missing file may inherit the desktop's legacy eframe record. Never fall back
/// to that record after a read or validation failure.
pub fn load(path: &Path, legacy: Option<&str>) -> io::Result<SavedLayouts> {
    let mut text = String::new();
    let serialized: &str = match File::open(path) {
        Ok(file) => {
            file.take(MAX_LAYOUT_BYTES as u64 + 1)
                .read_to_string(&mut text)?;
            &text
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => match legacy {
            Some(record) => record,
            None => return Ok(SavedLayouts::default()),
        },
        Err(error) => return Err(error),
    };
    SavedLayouts::decode(serialized).map_err(io::Error::other)
}

/// Serialize the whole read/merge/replace operation. Lock a stable sibling file
/// because renaming over the catalog replaces its inode.
pub fn update(
    path: &Path,
    legacy: Option<&str>,
    edit: impl FnOnce(&mut SavedLayouts) -> Result<(), &'static str>,
) -> io::Result<SavedLayouts> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing state directory"))?;
    fs::create_dir_all(parent)?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_added_extension("lock"))?;
    // A busy catalog stays retryable instead of blocking either UI thread.
    lock.try_lock()?;
    let mut saved = load(path, legacy)?;
    edit(&mut saved).map_err(io::Error::other)?;
    saved.validate().map_err(io::Error::other)?;
    let text = serde_json::to_vec(&saved)?;
    if text.len() > MAX_LAYOUT_BYTES {
        return Err(io::Error::other("Layout storage limit exceeded"));
    }
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(&text)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_workspace_keeps_previous_layout_file() {
        use pipewireao_gui::workspace::arrange::{LayoutPanel, MAX_PANELS};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layouts.json");
        update(&path, None, |saved| {
            saved.save("Original", &Default::default())
        })
        .unwrap();
        let original = fs::read(&path).unwrap();
        let result = update(&path, None, |saved| {
            saved.pinned = vec![LayoutPanel::RequestHistory; MAX_PANELS + 1];
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[test]
    fn failed_replacement_cleans_only_its_temporary_file_and_releases_the_lock() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("layouts.json");
        // Make the destination a directory after the read, forcing persist to fail.
        let result = update(&path, None, |_| {
            fs::create_dir(&path).unwrap();
            Ok(())
        });
        assert!(result.is_err());
        assert!(path.is_dir());
        assert!(path.with_added_extension("lock").is_file());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);

        fs::remove_dir(&path).unwrap();
        let saved = update(&path, None, |_| Ok(())).unwrap();
        assert_eq!(load(&path, None).unwrap(), saved);
    }
}
