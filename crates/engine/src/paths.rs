use anyhow::{Context, Result};
use std::env;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Paths {
    pub root: PathBuf,
    pub workspace: PathBuf,
    pub history: PathBuf,
}

impl Paths {
    pub fn discover(custom: Option<PathBuf>) -> Result<Self> {
        let exe = env::current_exe()?;
        let installation = exe.parent().context("Missing application folder")?;
        let (root, container) =
            if cfg!(target_os = "macos") && installation.ends_with("Contents/MacOS") {
                (
                    installation.parent().unwrap().join("Resources"),
                    installation
                        .ancestors()
                        .nth(3)
                        .context("Invalid app bundle")?,
                )
            } else {
                (installation.to_owned(), installation)
            };
        let portable = container.join("Alyp-data");
        let storage = env::var("ALYP_DESKTOP_STORAGE").unwrap_or_default();
        let data = env::var_os("ALYP_DATA").map(PathBuf::from).or_else(|| {
            (storage == "portable" || storage != "local" && portable.is_dir()).then_some(portable)
        });
        let root = if cfg!(debug_assertions) && !root.join("assets").is_dir() {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .nth(2)
                .unwrap()
                .to_owned()
        } else {
            root
        };
        let workspace = custom
            .or_else(|| data.as_ref().map(|p| p.join("workspace")))
            .or_else(|| config_data().map(|p| p.join("Alyp")))
            .context("Missing workspace folder")?;
        let history = if let Some(base) = data {
            base.join("history")
        } else {
            local_data()?.join("Alyp")
        };
        Ok(Self {
            root,
            workspace,
            history,
        })
    }

    pub fn assets(&self) -> PathBuf {
        self.root.join("assets")
    }
    pub fn sessions(&self) -> Result<PathBuf> {
        if env::var_os("ALYP_DATA").is_some() || cfg!(test) {
            return Ok(self.history.join("sessions"));
        }
        Ok(local_data()?.join("Alyp/sessions"))
    }
    pub fn recordings(&self) -> PathBuf {
        self.history.join("recordings")
    }
    pub fn platform_tools(&self) -> PathBuf {
        self.resource("platform-tools")
    }
    pub fn libraries(&self) -> PathBuf {
        if cfg!(target_os = "macos") && self.root.ends_with("Contents/Resources") {
            self.root.with_file_name("Frameworks")
        } else {
            self.runtime()
        }
    }
    pub fn runtime(&self) -> PathBuf {
        self.resource("runtime")
    }

    fn resource(&self, name: &str) -> PathBuf {
        let bundled = self.root.join(name);
        if cfg!(debug_assertions)
            && self.root
                == Path::new(env!("CARGO_MANIFEST_DIR"))
                    .ancestors()
                    .nth(2)
                    .unwrap()
            && !bundled.is_dir()
        {
            self.root.join("build").join(name)
        } else {
            bundled
        }
    }

    #[cfg(test)]
    pub(crate) fn isolated(folder: &Path) -> Self {
        Self {
            root: folder.to_owned(),
            workspace: folder.join("workspace"),
            history: folder.join("history"),
        }
    }
}

fn data_path(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn config_data() -> Option<PathBuf> {
    if cfg!(windows) {
        data_path("APPDATA").or_else(dirs::config_dir)
    } else {
        dirs::config_dir()
    }
}

fn local_data() -> Result<PathBuf> {
    if cfg!(windows) {
        data_path("LOCALAPPDATA").or_else(dirs::data_local_dir)
    } else {
        data_path("XDG_DATA_HOME").or_else(|| dirs::home_dir().map(|p| p.join(".local/share")))
    }
    .context("Missing application data folder")
}
