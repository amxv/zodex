/// Finish the move of an install from before 1.3.1 to `~/Applications`.
///
/// The updater of those releases has its installer compiled in, so it puts a
/// new release where the old one was: the CLI, the app and the Keychain helper
/// side by side. Run this release's installer on that app the next time Local
/// starts, or the menu bar app looks for updates. Then start this command
/// again from the new place, because a Keychain helper checks where its live
/// parent runs. Does nothing while Local runs, for a finished install and for a
/// development build.
#[cfg(target_os = "macos")]
fn finish_mac_move(paths: &zodex::local::LocalPaths) {
    if let Err(error) = try_finish_mac_move(paths) {
        eprintln!("Zodex could not move to ~/Applications yet: {error:#}");
    }
}

#[cfg(target_os = "macos")]
fn try_finish_mac_move(paths: &zodex::local::LocalPaths) -> Result<()> {
    use std::os::unix::process::CommandExt as _;
    use zodex::local::{LocalStatusDocument, LocalStatusState};

    let executable = env::current_exe()?.canonicalize()?;
    let Some(folder) = zodex::local::old_mac_install_dir(&executable) else {
        return Ok(());
    };
    let app = folder.join("Zodex.app");
    if !app.is_dir() || !is_this_mac_release(&app)? {
        return Ok(());
    }
    match LocalStatusDocument::inspect(paths)?.state {
        LocalStatusState::Unconfigured | LocalStatusState::Stopped => {}
        LocalStatusState::Running | LocalStatusState::Stale => return Ok(()),
    }

    let temp = tempfile::tempdir()?;
    let installer = temp.path().join("install.sh");
    fs::write(&installer, EMBEDDED_OPERATOR_INSTALLER)?;
    // The installer may quit the menu bar app that started this command, so it
    // must not write into that app's pipe.
    let log = temp.path().join("log");
    let output = File::create(&log)?;
    let status = Command::new("/bin/bash")
        .arg(&installer)
        .env("ZODEX_INSTALL_MODE", "operator")
        .env("ZODEX_BINARY_SOURCE_DIR", &folder)
        .env("ZODEX_INSTALL_DIR", &folder)
        .env("ZODEX_UPGRADE_MODE", "1")
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(output)
        .status()?;
    if !status.success() {
        let text = fs::read_to_string(&log).unwrap_or_default();
        bail!("{}", text.lines().last().unwrap_or("the installer failed"));
    }
    drop(temp);
    let home = env::var_os("HOME").context("HOME is not set")?;
    let error = Command::new(zodex::local::mac_app_cli(Path::new(&home)))
        .args(env::args_os().skip(1))
        .exec();
    Err(error).context("the moved Zodex could not start")
}

/// Whether `app` is this version, signed with the release certificate that the
/// embedded installer accepts.
#[cfg(target_os = "macos")]
fn is_this_mac_release(app: &Path) -> Result<bool> {
    let version = Command::new("/usr/bin/plutil")
        .args(["-extract", "ZodexVersion", "raw"])
        .arg(app.join("Contents/Info.plist"))
        .output()?;
    if String::from_utf8_lossy(&version.stdout).trim() != env!("CARGO_PKG_VERSION") {
        return Ok(false);
    }
    let certificate = EMBEDDED_OPERATOR_INSTALLER
        .lines()
        .find_map(|line| line.strip_prefix("certificate='")?.strip_suffix('\''))
        .context("the embedded installer names no certificate")?;
    Ok(Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict"])
        .arg(format!("-R=certificate leaf = H\"{certificate}\""))
        .arg(app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?
        .success())
}
