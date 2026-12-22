use anyhow::{Context, Result, bail};
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

/// Keep a read-only document open under its original name, even after saving a copy.
pub fn check_copy_target(source: &Path, target: &Path) -> Result<()> {
    if source == target || (target.try_exists()? && source.canonicalize()? == target.canonicalize()?) {
        bail!("The project is read-only. Choose a different file for the copy.");
    }
    Ok(())
}

struct PendingSave {
    path: PathBuf,
    committed: bool,
}

impl Drop for PendingSave {
    fn drop(&mut self) {
        // Only a file created exclusively by this save can be removed here.
        if !self.committed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Keep the original file intact until a complete archive is on the same filesystem.
pub fn save(
    target: &Path,
    encode: impl FnOnce(&mut BufWriter<File>) -> Result<()>,
) -> Result<()> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let permissions = match fs::metadata(target) {
        Ok(meta) if meta.permissions().readonly() => bail!("The destination is read-only"),
        Ok(meta) => Some(meta.permissions()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let (mut pending, file) = loop {
        let id = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = target.with_file_name(format!(".papercraft-{}-{id}.tmp", std::process::id()));
        if path == target {
            continue;
        }
        match File::create_new(&path) {
            Ok(file) => break (PendingSave { path, committed: false }, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error).context("Could not create temporary project file"),
        }
    };
    {
        let mut writer = BufWriter::new(file);
        if let Some(permissions) = permissions {
            writer.get_ref().set_permissions(permissions)?;
        }
        encode(&mut writer)?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
    }
    fs::rename(&pending.path, target).context("Could not replace the project file")?;
    pending.committed = true;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_save_preserves_the_original_and_removes_partial_output() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("papercraft-save-test-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let target = dir.join("original.craft");
        fs::write(&target, b"old")?;
        assert!(check_copy_target(&target, &dir.join(".").join("original.craft")).is_err());
        assert!(check_copy_target(&target, &dir.join("copy.craft")).is_ok());
        let result = save(&target, |out| {
            out.write_all(b"partial")?;
            bail!("simulated encoder failure")
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&target)?, b"old");
        assert_eq!(fs::read_dir(&dir)?.count(), 1);
        save(&target, |out| {
            out.write_all(b"new")?;
            Ok(())
        })?;
        assert_eq!(fs::read(&target)?, b"new");
        fs::remove_file(target)?;
        fs::remove_dir(dir)?;
        Ok(())
    }
}
