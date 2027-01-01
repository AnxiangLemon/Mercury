//! Shared process state. No GUI dependencies, so the same services run under cargo test.
use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};

type Emitter = dyn Fn(&str, Value) + Send + Sync;
type Grants = Arc<RwLock<HashSet<PathBuf>>>;

#[derive(Clone)]
pub struct Context {
    pub data_dir: PathBuf,
    emitter: Arc<Emitter>,
    inputs: Grants,
    outputs: Grants,
}

impl Context {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            emitter: Arc::new(|_, _| {}),
            inputs: Grants::default(),
            outputs: Grants::default(),
        }
    }
    pub fn with_emitter(mut self, f: impl Fn(&str, Value) + Send + Sync + 'static) -> Self {
        self.emitter = Arc::new(f);
        self
    }
    pub fn emit(&self, event: &str, payload: Value) {
        (self.emitter)(event, payload);
    }
    pub fn allow_read(&self, path: &Path) {
        if path.is_file()
            && let Ok(key) = path.canonicalize()
        {
            self.inputs
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key);
        }
    }
    pub fn allow_write(&self, path: &Path) {
        if let Some(key) = output_key(path) {
            self.outputs
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key);
        }
    }
    pub fn can_read(&self, path: &Path) -> bool {
        path.is_file()
            && path.canonicalize().is_ok_and(|key| {
                self.inputs
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .contains(&key)
            })
    }
    pub fn can_write(&self, path: &Path) -> bool {
        output_key(path).is_some_and(|key| {
            self.outputs
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&key)
        })
    }
}

fn output_key(path: &Path) -> Option<PathBuf> {
    // A Save dialog can name a file that does not exist yet. Never follow a symlink on write.
    if !path.is_absolute() || path.is_symlink() || path.is_dir() {
        return None;
    }
    Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?))
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    atomic_write_with(path, |file| file.write_all(bytes))
}

/// Write in the destination directory and replace the target only after all
/// writes have succeeded. Callers using a buffered writer must flush it before
/// returning so a failed flush cannot publish a partial file.
pub fn atomic_write_with<T>(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> std::io::Result<T>,
) -> Result<T, String> {
    let save = || -> std::io::Result<T> {
        let dir = path
            .parent()
            .filter(|v| !v.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        let result = write(tmp.as_file_mut())?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        Ok(result)
    };
    save().map_err(|e| format!("保存 {} 失败：{e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_stream_preserves_target_and_removes_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("capture.json");
        fs::write(&path, b"old").unwrap();
        let result = atomic_write_with(&path, |file| {
            file.write_all(b"part")?;
            Err::<(), _>(std::io::Error::other("interrupted"))
        });
        assert!(result.unwrap_err().contains("interrupted"));
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn grants_apply_only_to_files_selected_in_this_session() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::new(dir.path().to_owned());
        let a = dir.path().join("a.json");
        let b = dir.path().join("b.json");
        ctx.allow_write(&a);
        assert!(ctx.clone().can_write(&a));
        assert!(!ctx.can_write(&b));
        atomic_write(&a, b"1").unwrap();
        atomic_write(&a, b"2").unwrap();
        assert_eq!(fs::read(&a).unwrap(), b"2");
        assert!(!ctx.can_read(&a));
        ctx.allow_read(&a);
        assert!(ctx.clone().can_read(&a));
        assert!(!Context::new(dir.path().to_owned()).can_read(&a));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
