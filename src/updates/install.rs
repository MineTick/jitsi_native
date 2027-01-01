use anyhow::{ensure, Context, Result};
use rustix::fs::{renameat_with, RenameFlags, CWD};
use std::env;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(target_os = "macos")]
const NAME: &str = "Jitsi Native.app";
#[cfg(not(target_os = "macos"))]
const NAME: &str = "jitsi-native";

fn executable(path: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        path.join("Contents/MacOS/jitsi-native")
    } else {
        path.to_owned()
    }
}

pub(super) fn location() -> Result<PathBuf> {
    let home = PathBuf::from(env::var_os("HOME").context("Нет домашней папки")?);
    #[cfg(target_os = "macos")]
    let dirs = [PathBuf::from("/Applications"), home.join("Applications")];
    #[cfg(not(target_os = "macos"))]
    let dirs = [home.join(".local/bin")];
    let running = env::current_exe()?.canonicalize()?;
    dirs.into_iter()
        .map(|dir| dir.join(NAME))
        .find(|app| !app.is_symlink() && executable(app) == running)
        .context("Запустите установленное приложение")
}

#[cfg(not(target_os = "macos"))]
fn unpack(archive: &Path, staged: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let file = File::create_new(staged)?;
    let status = Command::new("/usr/bin/tar")
        .env_remove("TAR_OPTIONS")
        .args(["-xOzf"])
        .arg(archive)
        .arg("jitsi-native/target/release/jitsi-native")
        .stdout(file.try_clone()?)
        .status()?;
    ensure!(status.success(), "Не удалось извлечь приложение");
    file.set_permissions(fs::Permissions::from_mode(0o755))?;
    file.sync_all()?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn unpack(archive: &Path, staged: &Path) -> Result<()> {
    // Never recursively clean up a mount point if hdiutil failed to detach.
    let mount = tempfile::tempdir()?.keep();
    let result = (|| -> Result<()> {
        let plist = staged.with_extension("plist");
        let status = Command::new("/usr/bin/hdiutil")
            .args(["attach", "-readonly", "-nobrowse", "-plist", "-mountpoint"])
            .arg(&mount)
            .arg(archive)
            .stdout(File::create_new(&plist)?)
            .status()?;
        ensure!(status.success(), "Не удалось открыть DMG");
        let copy = Command::new("/usr/bin/ditto")
            .arg(mount.join(NAME))
            .arg(staged)
            .status();
        let mut detach = Command::new("/usr/bin/hdiutil")
            .arg("detach")
            .arg(&mount)
            .status()?;
        // EBUSY can leave the private read-only disk attached without a mount point.
        if detach.code() == Some(16) {
            let disk = Command::new("/usr/bin/plutil")
                .args(["-extract", "system-entities.0.dev-entry", "raw"])
                .arg(&plist)
                .output()?;
            let device = std::str::from_utf8(&disk.stdout)?.trim();
            if disk.status.success() && device.starts_with("/dev/disk") {
                detach = Command::new("/usr/bin/hdiutil")
                    .args(["detach", "-force", device])
                    .status()?;
            }
        }
        ensure!(detach.success(), "Не удалось отключить DMG");
        ensure!(copy?.success(), "Не удалось скопировать приложение");
        Ok(())
    })();
    let _ = fs::remove_dir(mount);
    result?;
    let status = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(staged)
        .status()?;
    ensure!(
        status.success(),
        "Проверка подписи приложения macOS не прошла"
    );
    Ok(())
}

fn check_version(app: &Path, expected: &str, arg: &str) -> Result<()> {
    use std::{
        process::Stdio,
        time::{Duration, Instant},
    };
    let mut child = Command::new(executable(app))
        .arg(arg)
        .env_remove("DYLD_LIBRARY_PATH")
        .env_remove("DYLD_FRAMEWORK_PATH")
        .stdout(Stdio::piped())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(30);
    while child.try_wait()?.is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("Приложение не ответило при проверке запуска");
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let output = child.wait_with_output()?;
    ensure!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == expected,
        "Не удалось подтвердить версию приложения"
    );
    Ok(())
}

pub(super) fn apply(bytes: &[u8], version: &str, restart: bool) -> Result<()> {
    let live = location()?;
    let lock = File::open(executable(&live))?;
    lock.try_lock().context("Приложение уже обновляется")?;
    check_version(&live, super::CURRENT, "--version")?;
    let work = tempfile::Builder::new()
        .prefix(".jitsi-update-")
        .tempdir_in(live.parent().unwrap())
        .context("Нет доступа к папке установки")?;
    let archive = work.path().join(super::ASSET);
    fs::write(&archive, bytes)?;
    let staged = work.path().join(NAME);
    unpack(&archive, &staged)?;
    check_version(&staged, version, "--version")?;
    replace(work, &live, version, restart)
}

fn replace(work: tempfile::TempDir, live: &Path, version: &str, restart: bool) -> Result<()> {
    let staged = work.path().join(NAME);
    let swap = || renameat_with(CWD, live, CWD, &staged, RenameFlags::EXCHANGE);
    swap().context("Не удалось заменить приложение")?;
    let result = check_version(live, version, "--verify-update").and_then(|_| {
        if restart {
            Command::new(executable(live)).spawn()?;
        }
        Ok(())
    });
    if result.is_err() && swap().is_err() {
        anyhow::bail!(
            "Не удалось откатить обновление. Прежняя версия в {}",
            work.keep().display()
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn stub(path: &Path, version: &str) -> Result<()> {
        let path = executable(path);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, format!("#!/bin/sh\necho {version}\n"))?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
        Ok(())
    }

    #[test]
    fn swaps_only_after_verification_and_restores_on_error() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let live = dir.path().join(NAME);
        stub(&live, "1.0.0")?;
        for version in ["wrong", "2.0.0"] {
            let work = tempfile::tempdir_in(dir.path())?;
            stub(&work.path().join(NAME), "2.0.0")?;
            let result = replace(work, &live, version, false);
            assert_eq!(result.is_ok(), version == "2.0.0");
            check_version(
                &live,
                if result.is_ok() { "2.0.0" } else { "1.0.0" },
                "--version",
            )?;
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn extracts_only_the_installed_binary() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("jitsi-native");
        stub(&source.join("target/release/jitsi-native"), "2.0.0")?;
        fs::write(source.join("install.sh"), "ignored")?;
        let archive = dir.path().join(super::super::ASSET);
        assert!(Command::new("/usr/bin/tar")
            .current_dir(dir.path())
            .arg("-czf")
            .arg(&archive)
            .arg("jitsi-native")
            .status()?
            .success());
        let staged = dir.path().join("new");
        unpack(&archive, &staged)?;
        check_version(&staged, "2.0.0", "--version")
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a packaged DMG from packaging/macos/build.sh"]
    fn bundled_update() -> Result<()> {
        let archive = PathBuf::from(env::var("JITSI_TEST_DMG")?);
        let dir = tempfile::tempdir()?;
        let live = dir.path().join(NAME);
        stub(&live, "0.0.1")?;
        let work = tempfile::tempdir_in(dir.path())?;
        unpack(&archive, &work.path().join(NAME))?;
        replace(work, &live, super::super::CURRENT, false)
    }
}
