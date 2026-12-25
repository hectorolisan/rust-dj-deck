//! What the file manager of the system does with a track.

use crate::i18n::t;
use std::path::Path;
use std::process::Command;

/// Name of the option that shows a file.
pub fn show_name() -> &'static str {
    if cfg!(windows) {
        t("Show in Explorer", "Mostrar en el Explorador")
    } else if cfg!(target_os = "macos") {
        t("Show in Finder", "Mostrar en Finder")
    } else {
        t("Show in folder", "Mostrar en la carpeta")
    }
}

#[cfg(windows)]
fn command(path: &Path) -> Command {
    use std::os::windows::process::CommandExt;
    // It takes a path with / for a wrong one and opens another folder: this leaves only \.
    let path: std::path::PathBuf = path.components().collect();
    let mut command = Command::new("explorer");
    // Explorer only understands quotes around the path, not around the whole argument.
    command.raw_arg(format!("/select,\"{}\"", path.display()));
    command
}

#[cfg(target_os = "macos")]
fn command(path: &Path) -> Command {
    let mut command = Command::new("open");
    command.arg("-R").arg(path);
    command
}

#[cfg(not(any(windows, target_os = "macos")))]
fn command(path: &Path) -> Command {
    let mut command = Command::new("xdg-open");
    command.arg(path.parent().unwrap_or(path));
    command
}

/// Opens a folder.
pub fn open(folder: &Path) -> rust_dj_core::Result<()> {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let folder: std::path::PathBuf = folder.components().collect();
    let mut child = Command::new(program).arg(folder).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

pub fn show(path: &Path) -> rust_dj_core::Result<()> {
    // Explorer opens another folder when the file is missing.
    std::fs::metadata(path)?;
    let mut child = command(path).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

pub fn trash(path: &Path) -> rust_dj_core::Result<()> {
    #[allow(unused_mut)]
    let mut context = trash::TrashContext::new();
    // The default asks for permission to control Finder.
    #[cfg(target_os = "macos")]
    trash::macos::TrashContextExtMacos::set_delete_method(&mut context, trash::macos::DeleteMethod::NsFileManager);
    Ok(context.delete(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_carries_the_whole_path() {
        let path = Path::new("music").join("Sal y luz, remix.mp3");
        let command = command(&path);
        let last = command.get_args().last().unwrap().to_string_lossy().into_owned();
        if cfg!(windows) {
            assert_eq!(last, "/select,\"music\\Sal y luz, remix.mp3\"");
        } else if cfg!(target_os = "macos") {
            assert_eq!(last, "music/Sal y luz, remix.mp3");
        } else {
            assert_eq!(last, "music");
        }
    }

    #[cfg(windows)]
    #[test]
    fn explorer_gets_no_slashes() {
        let command = command(Path::new("C:/music/data\\a.mp3"));
        assert_eq!(command.get_args().last().unwrap(), "/select,\"C:\\music\\data\\a.mp3\"");
    }

    #[test]
    fn missing_file_is_an_error() {
        assert!(show(Path::new("no such file.mp3")).is_err());
        assert!(trash(Path::new("no such file.mp3")).is_err());
    }
}
