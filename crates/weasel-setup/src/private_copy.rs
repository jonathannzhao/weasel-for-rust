// SPDX-FileCopyrightText: RIME Developers
// SPDX-FileCopyrightText: 2026 jonathannzhao
// SPDX-License-Identifier: GPL-3.0-only
//! An app installed as a package may have a copy of its own of the user's registry and of the folders made in AppData. The
//! programs it starts see the same. What setup leaves there is missing for everybody else and when Windows starts the next time:
//! the words of the user would be gone. So setup finds out, and lets the desktop, which is no such app, start it once more.

use std::path::Path;
use std::time::Duration;

use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IDispatch, IServiceProvider,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_RoamingAppData, IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellView, IShellWindows,
    SID_STopLevelBrowser, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{BSTR, Interface};

use crate::product::PRODUCT;
use crate::real::{known_folder, log};

/// Tells the second instance the file for its exit code.
const OUTSIDE: &str = "/outside";
/// These write nothing for the user, or are asked for by an instance that has left already.
const MAY_STAY: [&str; 6] = [OUTSIDE, "/machine-install", "/machine-uninstall", "--dry-run", "/?", "/help"];
/// Somebody may take his time in a dialog.
const PATIENCE: Duration = Duration::from_secs(1800);
const PAUSE: Duration = Duration::from_millis(200);

/// True if a folder made in `roaming` turns up in the copy which one of the packages below `local` has.
fn goes_to_a_copy(roaming: &Path, local: &Path) -> bool {
    let name = format!("{PRODUCT}-setup-{}", std::process::id());
    let probe = roaming.join(&name);
    if std::fs::create_dir(&probe).is_err() {
        return false;
    }
    let packages = std::fs::read_dir(local.join("Packages")).into_iter().flatten().flatten();
    let copied = packages.into_iter().any(|p| p.path().join("LocalCache").join("Roaming").join(&name).is_dir());
    let _ = std::fs::remove_dir(&probe);
    copied
}

/// One argument for a command line. A path holds no quotes, but backslashes before the closing one count twice.
fn quoted(arg: &str) -> String {
    let at_the_end = arg.len() - arg.trim_end_matches('\\').len();
    if arg.is_empty() || arg.contains([' ', '\t']) { format!("\"{arg}{}\"", "\\".repeat(at_the_end)) } else { arg.into() }
}

fn start_by_desktop(program: &Path, args: &str) -> windows::core::Result<()> {
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        let (nowhere, mut window) = (VARIANT::default(), 0);
        let desktop = windows.FindWindowSW(&nowhere, &nowhere, SWC_DESKTOP, &mut window, SWFO_NEEDDISPATCH)?;
        let browser: IShellBrowser = desktop.cast::<IServiceProvider>()?.QueryService(&SID_STopLevelBrowser)?;
        let view: IShellView = browser.QueryActiveShellView()?;
        let folder: IDispatch = view.GetItemObject(SVGIO_BACKGROUND)?;
        let shell: IShellDispatch2 = folder.cast::<IShellFolderViewDual>()?.Application()?.cast()?;
        let text = |s: &str| VARIANT::from(BSTR::from(s));
        let program = BSTR::from(&*program.to_string_lossy());
        shell.ShellExecute(&program, &text(args), &text(""), &text("open"), &VARIANT::from(SW_SHOWNORMAL.0))
    }
}

/// Runs this program once more where everybody sees what it writes, and returns the exit code of that instance.
/// `None`: there is no need for it, or it cannot be done.
pub fn leave(args: &[String]) -> Option<i32> {
    if args.iter().any(|a| MAY_STAY.contains(&a.as_str())) {
        return None;
    }
    if !goes_to_a_copy(&known_folder(&FOLDERID_RoamingAppData)?, &known_folder(&FOLDERID_LocalAppData)?) {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let answer = std::env::temp_dir().join(format!("{PRODUCT}-setup-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&answer);
    let mut line: Vec<String> = args.iter().map(|a| quoted(a)).collect();
    line.extend([OUTSIDE.into(), quoted(&answer.to_string_lossy())]);
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let started = start_by_desktop(&exe, &line.join(" "));
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    if let Err(e) = started {
        log(&format!("inside a packaged app, which keeps what is written here for itself; the desktop does not help: {e}"));
        return None;
    }
    log("inside a packaged app, which keeps what is written here for itself: started again by the desktop");
    for _ in 0..PATIENCE.as_millis() / PAUSE.as_millis() {
        std::thread::sleep(PAUSE);
        if let Some(code) = std::fs::read_to_string(&answer).ok().and_then(|s| s.trim().parse().ok()) {
            let _ = std::fs::remove_file(&answer);
            return Some(code);
        }
    }
    Some(1)
}

/// The second instance: takes its own option out of the arguments and returns the file for the exit code.
pub fn has_left(args: &mut Vec<String>) -> Option<String> {
    let at = args.iter().position(|a| a == OUTSIDE)?;
    let file = args.get(at + 1).cloned();
    args.truncate(at);
    file
}

/// Tells the first instance how it went.
pub fn answer(file: &str, code: i32) {
    let (file, part) = (Path::new(file), format!("{file}.part"));
    // written elsewhere first: the other one must not read half a number
    if std::fs::write(&part, code.to_string()).is_ok() && std::fs::rename(&part, file).is_err() {
        let _ = std::fs::remove_file(&part);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_turns_up_in_a_package_is_noticed() {
        let root = std::env::temp_dir().join(format!("weasel-rs-private-{}", std::process::id()));
        let (local, roaming) = (root.join("Local"), root.join("Roaming"));
        let copy = local.join("Packages").join("App_1x2y").join("LocalCache").join("Roaming");
        std::fs::create_dir_all(&copy).unwrap();
        std::fs::create_dir_all(&roaming).unwrap();
        assert!(!goes_to_a_copy(&roaming, &local));
        assert!(goes_to_a_copy(&copy, &local)); // as if the system had led us there
        assert!(!goes_to_a_copy(&root.join("missing"), &local));
        assert!(!goes_to_a_copy(&roaming, &root.join("missing")));
        for dir in [&copy, &roaming] {
            assert_eq!(std::fs::read_dir(dir).unwrap().count(), 0, "the probe is still there");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_second_instance_gets_the_same_arguments_and_answers() {
        let file = std::env::temp_dir().join(format!("weasel-rs answer {}.txt", std::process::id()));
        let file = file.to_str().unwrap();
        let mut args: Vec<String> = ["/s", OUTSIDE, file].map(String::from).to_vec();
        assert_eq!(has_left(&mut args).as_deref(), Some(file));
        assert_eq!(args, ["/s"]);
        assert_eq!(has_left(&mut args), None);
        answer(file, 3010);
        assert_eq!(std::fs::read_to_string(file).unwrap(), "3010");
        std::fs::remove_file(file).unwrap();
        assert_eq!(quoted("/s"), "/s");
        assert_eq!(quoted(r"/userdir:C:\my words"), r#""/userdir:C:\my words""#);
        assert_eq!(quoted(r"/userdir:C:\my words\\"), r#""/userdir:C:\my words\\\\""#);
    }

    #[test]
    fn instances_that_need_not_leave_stay() {
        for option in MAY_STAY {
            assert_eq!(leave(&[option.to_string()]), None);
        }
    }
}
