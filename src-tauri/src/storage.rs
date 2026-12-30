use std::{
    env, fs, io,
    path::{Path, PathBuf},
};
use tauri::{
    Manager,
    utils::config::{AppConfig, AppDirectoriesOverride},
};

/// Tauri creates configured windows before the setup hook. Select the WebView2
/// directory here and keep the same decision for Mercury's workspace in setup.
pub struct Storage {
    workspace: Option<PathBuf>,
}

impl Storage {
    pub fn configure(config: &mut AppConfig) -> io::Result<Self> {
        Self::resolve(
            config,
            &env::current_exe()?,
            env::var_os("MERCURY_RUST_DATA_DIR").map(PathBuf::from),
        )
    }

    fn resolve(
        config: &mut AppConfig,
        exe: &Path,
        override_dir: Option<PathBuf>,
    ) -> io::Result<Self> {
        if override_dir.as_ref().is_some_and(|dir| !dir.is_absolute()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "MERCURY_RUST_DATA_DIR 必须使用绝对路径",
            ));
        }
        let root = exe
            .parent()
            .ok_or_else(|| io::Error::other("无法确定程序目录"))?;
        let portable = match fs::metadata(root.join(".portable")) {
            Ok(meta) => meta.is_file(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(e),
        };
        if portable {
            // Scope Tauri to a dedicated subdirectory, never the directory
            // containing the executable and potentially other applications.
            config.app_directories_override =
                Some(AppDirectoriesOverride::Root(root.join("WebView2")));
        }
        Ok(Self {
            workspace: override_dir.or_else(|| portable.then(|| root.join("data"))),
        })
    }

    pub fn data_path(self, app: &tauri::App) -> Result<PathBuf, Box<dyn std::error::Error>> {
        let dir = match self.workspace {
            Some(dir) => dir,
            None => app.path().app_local_data_dir()?.join("data"),
        };
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_uses_sibling_directories_even_when_marker_changes_after_configure() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("便携 版");
        fs::create_dir(&root).unwrap();
        let marker = root.join(".portable");
        fs::write(&marker, []).unwrap();
        let mut config = AppConfig::default();
        let storage = Storage::resolve(&mut config, &root.join("Mercury.exe"), None).unwrap();
        fs::remove_file(marker).unwrap();
        assert_eq!(storage.workspace, Some(root.join("data")));
        assert!(matches!(
            config.app_directories_override,
            Some(AppDirectoriesOverride::Root(path)) if path == root.join("WebView2")
        ));
    }

    #[test]
    fn installed_mode_does_not_adopt_an_existing_data_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("data")).unwrap();
        let mut config = AppConfig::default();
        let exe = root.join("Mercury.exe");
        let storage = Storage::resolve(&mut config, &exe, None).unwrap();
        assert!(storage.workspace.is_none());
        assert!(config.app_directories_override.is_none());
        fs::create_dir(root.join(".portable")).unwrap();
        let storage = Storage::resolve(&mut config, &exe, None).unwrap();
        assert!(storage.workspace.is_none());
        assert!(config.app_directories_override.is_none());
    }

    #[test]
    fn explicit_workspace_takes_precedence_without_relocating_webview() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let explicit = root.join("custom");
        let exe = root.join("Mercury.exe");
        for portable in [false, true] {
            if portable {
                fs::write(root.join(".portable"), []).unwrap();
            }
            let mut config = AppConfig::default();
            let storage = Storage::resolve(&mut config, &exe, Some(explicit.clone())).unwrap();
            assert_eq!(storage.workspace.as_ref(), Some(&explicit));
            assert_eq!(config.app_directories_override.is_some(), portable);
            assert!(Storage::resolve(&mut config, &exe, Some("relative".into())).is_err());
        }
    }
}
