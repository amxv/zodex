//! Where Zodex lives on macOS: the CLI is inside `Zodex.app` in
//! `~/Applications`, and the `zodex` command links to it, so both are always
//! replaced together. Releases before 1.3.1 kept the CLI, the app and the
//! Keychain helper side by side, usually in `~/.local/bin`.
//! `scripts/install.sh` creates the layout and moves old installs.

use std::path::{Path, PathBuf};

const APP: &str = "Zodex.app";
const CLI: &str = "Contents/Helpers/zodex";

fn bundle_of(executable: &Path) -> Option<PathBuf> {
    let app = executable.ancestors().nth(3)?;
    (app.file_name()? == APP && executable == app.join(CLI)).then(|| app.to_path_buf())
}

/// The menu bar app that belongs to `executable` (symlinks resolved).
pub fn mac_app_for(executable: &Path) -> Option<PathBuf> {
    bundle_of(executable).or_else(|| Some(executable.parent()?.join(APP)))
}

/// The CLI inside `~/Applications/Zodex.app`.
pub fn mac_app_cli(home: &Path) -> PathBuf {
    home.join("Applications").join(APP).join(CLI)
}

/// The folder of an install from before 1.3.1, given any of its programs.
pub fn old_mac_install_dir(executable: &Path) -> Option<PathBuf> {
    let Some(app) = bundle_of(executable) else {
        return executable.parent().map(Path::to_path_buf);
    };
    // The updater of an old release puts the new app beside a standalone CLI.
    let folder = app.parent()?;
    std::fs::symlink_metadata(folder.join("zodex"))
        .is_ok_and(|meta| meta.is_file())
        .then(|| folder.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_a_finished_install_from_an_old_one() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path();
        let app = folder.join(APP);
        let inside = app.join(CLI);
        assert_eq!(mac_app_for(&inside), Some(app.clone()));
        assert_eq!(old_mac_install_dir(&inside), None);

        let standalone = folder.join("zodex");
        assert_eq!(mac_app_for(&standalone), Some(app));
        assert_eq!(old_mac_install_dir(&standalone), Some(folder.to_path_buf()));
        std::fs::write(&standalone, "cli").unwrap();
        assert_eq!(old_mac_install_dir(&inside), Some(folder.to_path_buf()));

        assert_eq!(
            mac_app_cli(Path::new("/Users/example")),
            Path::new("/Users/example/Applications/Zodex.app/Contents/Helpers/zodex")
        );
    }
}
