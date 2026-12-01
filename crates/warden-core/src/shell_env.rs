//! macOS starts apps from Finder / the Dock with a bare PATH (`/usr/bin:/bin:/usr/sbin:/sbin`), so
//! tools installed with Homebrew, npm (nvm) or pipx look missing and CI recipes fail to start.
//! [`fix_path`] runs once at startup: it asks the user's login shell for its PATH and puts that (plus
//! common install folders) in front of the inherited one, so tool detection and every child process
//! see the same tools as the user's terminal.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MARKER: &str = "__WARDEN_PATH__=";
const SHELL_TIMEOUT: Duration = Duration::from_secs(4);

/// The PATH from `$SHELL -ilc` (interactive login, so `.zprofile`, `.zshrc`, nvm etc. run).
/// `None` when the shell fails or takes longer than a few seconds.
pub fn login_shell_path() -> Option<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let mut child = Command::new(&shell)
        .args(["-ilc", &format!("printf '{MARKER}%s\\n' \"$PATH\"")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + SHELL_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = child.wait_with_output().ok()?;
    parse_marked_path(&String::from_utf8_lossy(&out.stdout))
}

/// The value after the marker line (rc files may print other output first).
pub fn parse_marked_path(stdout: &str) -> Option<String> {
    stdout
        .lines()
        .rev()
        .find_map(|l| l.trim().strip_prefix(MARKER))
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
}

/// Folders tools are commonly installed in, for when the login shell gives nothing.
fn common_dirs() -> Vec<PathBuf> {
    let mut v = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/opt/homebrew/sbin"),
        PathBuf::from("/usr/local/bin"),
    ];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for d in [".local/bin", ".cargo/bin", ".volta/bin", ".bun/bin", ".claude/local"] {
            v.push(home.join(d));
        }
    }
    v
}

/// `login` first, then `inherited`, then common folders; duplicates and empty entries dropped.
pub fn merge_paths(login: Option<&str>, inherited: Option<&OsString>, extra: &[PathBuf]) -> OsString {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf| {
        if !p.as_os_str().is_empty() && !dirs.contains(&p) {
            dirs.push(p);
        }
    };
    if let Some(l) = login {
        std::env::split_paths(l).for_each(&mut push);
    }
    if let Some(i) = inherited {
        std::env::split_paths(i).for_each(&mut push);
    }
    extra.iter().cloned().for_each(&mut push);
    std::env::join_paths(dirs).unwrap_or_default()
}

/// Sets this process's PATH to the merged one. Call once, early, before other threads start.
/// Returns the new PATH.
pub fn fix_path() -> OsString {
    let login = login_shell_path();
    let merged = merge_paths(login.as_deref(), std::env::var_os("PATH").as_ref(), &common_dirs());
    std::env::set_var("PATH", &merged);
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_line_is_found_after_rc_noise() {
        let out = "Welcome!\nnvm: using node 24\n__WARDEN_PATH__=/a/bin:/b/bin\n";
        assert_eq!(parse_marked_path(out).as_deref(), Some("/a/bin:/b/bin"));
        assert_eq!(parse_marked_path("no marker"), None);
        assert_eq!(parse_marked_path("__WARDEN_PATH__=\n"), None);
    }

    #[test]
    fn merge_puts_login_first_and_dedupes() {
        let inherited = OsString::from("/usr/bin:/bin");
        let merged = merge_paths(
            Some("/opt/homebrew/bin:/usr/bin"),
            Some(&inherited),
            &[PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/x/bin")],
        );
        assert_eq!(merged, OsString::from("/opt/homebrew/bin:/usr/bin:/bin:/x/bin"));
        let no_login = merge_paths(None, Some(&inherited), &[PathBuf::from("/x/bin")]);
        assert_eq!(no_login, OsString::from("/usr/bin:/bin:/x/bin"));
    }

    #[test]
    fn real_login_shell_returns_a_path() {
        // The machine running the tests has a working shell; a missing one just yields None.
        if let Some(p) = login_shell_path() {
            assert!(p.contains("/usr/bin"), "{p}");
        }
    }
}
