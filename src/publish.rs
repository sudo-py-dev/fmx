//! Moving finished files from a job's private folder to where they belong.

use std::path::Path;

/// Moves everything in `staging` into `folder` without replacing a file there.
/// An error can leave finished files behind, but never touches existing ones.
pub fn publish_all(staging: &Path, folder: &Path) -> std::io::Result<()> {
    share_like_new_files(staging)?;
    for entry in std::fs::read_dir(staging)? {
        let entry = entry?;
        publish(&entry.path(), &folder.join(entry.file_name()))?;
    }
    Ok(())
}

/// Temporary files are readable by their owner only. Gives the files right
/// inside `staging` the permissions any new file of this user has.
#[cfg(unix)]
fn share_like_new_files(staging: &Path) -> std::io::Result<()> {
    let sample = staging.join(".permissions");
    std::fs::File::create_new(&sample)?;
    let usual = std::fs::metadata(&sample)?.permissions();
    std::fs::remove_file(&sample)?;
    for entry in std::fs::read_dir(staging)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            std::fs::set_permissions(entry.path(), usual.clone())?;
        }
    }
    Ok(())
}

/// Windows files take their permissions from the folder they are in.
#[cfg(not(unix))]
fn share_like_new_files(_: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Publishes without replacing an existing destination, including dangling links.
pub fn publish(source: &Path, target: &Path) -> std::io::Result<()> {
    let kind = std::fs::symlink_metadata(source)?.file_type();
    if kind.is_file() {
        // Staging is on the same filesystem. Linking is atomic and fails if the
        // destination exists; unlike rename, it cannot overwrite another file.
        match std::fs::hard_link(source, target) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
            // FAT/exFAT and some network filesystems cannot create hard links.
            Err(_) => move_exclusive(source, target),
        }
    } else if kind.is_dir() {
        std::fs::create_dir(target)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            publish(&entry.path(), &target.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "conversion produced a symlink or special file",
        ))
    }
}

/// Renames without replacing, which needs no second copy of the file, and
/// copies only where the disk cannot do that.
fn move_exclusive(source: &Path, target: &Path) -> std::io::Result<()> {
    let staged = tempfile::TempPath::try_from_path(source)?;
    match staged.persist_noclobber(target) {
        Ok(()) => Ok(()),
        Err(e) => {
            // Staging still owns the file; do not delete it here.
            e.path.keep()?;
            if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                return Err(e.error);
            }
            copy_exclusive(source, target)
        }
    }
}

pub fn copy_exclusive(source: &Path, target: &Path) -> std::io::Result<()> {
    let mut input = std::fs::File::open(source)?;
    // Exclusive creation also rejects dangling links and late collisions.
    let mut output = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)?;
    let copied = std::io::copy(&mut input, &mut output).and_then(|_| output.sync_all());
    drop(output);
    if copied.is_err() {
        // This half of a file is ours: it was created above.
        let _ = std::fs::remove_file(target);
    }
    copied
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_copy_that_fails_leaves_no_broken_file_under_the_final_name() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("video.mp4");
        // Reading a folder as a file fails after the target was created.
        assert!(copy_exclusive(dir.path(), &target).is_err());
        assert!(!target.exists());
    }

    #[test]
    fn moving_never_replaces_a_file_and_keeps_the_source_then() {
        let dir = tempfile::tempdir().unwrap();
        let (source, target) = (dir.path().join("new"), dir.path().join("there"));
        std::fs::write(&source, "new").unwrap();
        std::fs::write(&target, "old").unwrap();
        for publish in [move_exclusive, copy_exclusive] {
            let error = publish(&source, &target).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
            assert_eq!(std::fs::read(&source).unwrap(), b"new");
            assert_eq!(std::fs::read(&target).unwrap(), b"old");
        }
        let free = dir.path().join("free");
        move_exclusive(&source, &free).unwrap();
        assert_eq!(std::fs::read(&free).unwrap(), b"new");
    }
}
