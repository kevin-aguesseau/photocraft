//! Brings the model behind Select › By Description (SAM 3, on this computer) to the sessions of the
//! app and the CLI. Its files are the person's own: PhotoCraft ships none and downloads none.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use photocraft_segment::sam3::Sam3;

/// Where the model's files may be: the folder `PHOTOCRAFT_SAM3_DIR` names and no other, or
/// `models/sam3` in PhotoCraft's `settings` folder, then in LightCraft's, which has the same files.
fn folders(env: impl Fn(&str) -> Option<OsString>, settings: Option<&Path>) -> Vec<PathBuf> {
    let set = |name: &str| env(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = set("PHOTOCRAFT_SAM3_DIR") {
        return vec![dir];
    }
    let lightcraft = set("LIGHTCRAFT_CONFIG_DIR").or_else(|| {
        if cfg!(target_os = "macos") {
            set("HOME").map(|h| h.join("Library/Application Support/LightCraft"))
        } else if cfg!(windows) {
            set("APPDATA").map(|a| a.join("LightCraft"))
        } else {
            set("XDG_CONFIG_HOME").or_else(|| set("HOME").map(|h| h.join(".config"))).map(|c| c.join("lightcraft"))
        }
    });
    settings.map(Path::to_path_buf).into_iter().chain(lightcraft).map(|d| d.join("models").join("sam3")).collect()
}

/// Offer the model to every session made from now on. It is read when somebody first asks for it.
pub fn install(settings: Option<&Path>) {
    photocraft_engine::named_cmds::install_finder(Arc::new(Sam3::new(folders(|k| std::env::var_os(k), settings))));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_folder_is_the_only_one() {
        let env = |named: bool| move |k: &str| (k == "HOME" || k == "APPDATA" || (named && k == "PHOTOCRAFT_SAM3_DIR")).then(|| OsString::from("/here"));
        assert_eq!(folders(env(true), Some(Path::new("/settings"))), [PathBuf::from("/here")]);
        let found = folders(env(false), Some(Path::new("/settings")));
        assert_eq!((found.len(), found[0].starts_with("/settings")), (2, true));
    }
}
