//! Where Hiero keeps things, and how it spells folders, on Unix and Windows.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The home directory (`~`): `HOME`, or `USERPROFILE` on Windows.
pub fn home_dir() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).filter(|h| !h.is_empty()).map(PathBuf::from)
}

/// `~` and `~/rest` (also `~\rest` on Windows) expanded; anything else as is.
pub fn expand_home(p: &str) -> PathBuf {
    let sep = |c: char| c == '/' || (cfg!(windows) && c == '\\');
    match (p.strip_prefix('~'), home_dir()) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(sep) => {
            home.join(rest.trim_start_matches(sep))
        }
        _ => PathBuf::from(p),
    }
}

/// An explicit XDG variable always wins (like herdr-core); otherwise on Windows
/// the per-user app folder, otherwise `~/<unix_default>`.
fn base_dir(xdg: Option<OsString>, windows_dir: Option<OsString>, unix_default: &str) -> PathBuf {
    let set = |v: Option<OsString>| v.filter(|p| !p.is_empty()).map(PathBuf::from);
    if let Some(p) = set(xdg) {
        return p;
    }
    if cfg!(windows)
        && let Some(p) = set(windows_dir)
    {
        return p;
    }
    expand_home(&format!("~/{unix_default}"))
}

/// Config folder: `$XDG_CONFIG_HOME`, `%APPDATA%`, or `~/.config`.
pub fn config_base() -> PathBuf {
    base_dir(std::env::var_os("XDG_CONFIG_HOME"), std::env::var_os("APPDATA"), ".config")
}

/// State and logs folder: `$XDG_STATE_HOME`, `%LOCALAPPDATA%`, or `~/.local/state`.
pub fn state_base() -> PathBuf {
    base_dir(std::env::var_os("XDG_STATE_HOME"), std::env::var_os("LOCALAPPDATA"), ".local/state")
}

/// Drop the `\\?\` prefix Windows `canonicalize` adds, so folders read as `C:\x`.
/// Other verbatim forms (devices, odd names) are left alone.
pub fn strip_verbatim(p: &str) -> String {
    if let Some(rest) = p.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = p.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'\\') {
            return rest.to_string();
        }
    }
    p.to_string()
}

/// The canonical absolute form of `p` as text, with no verbatim prefix.
pub fn canonical(p: &Path) -> std::io::Result<String> {
    Ok(strip_verbatim(&p.canonicalize()?.to_string_lossy()))
}

/// The program's name in a command line's first word: the part after the last separator.
pub fn program_name(word: &str) -> &str {
    word.rsplit(['/', '\\']).next().unwrap_or(word)
}

/// Whether an executable named `cmd` sits on `PATH`.
#[cfg_attr(windows, allow(dead_code))]
pub fn on_path(cmd: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file()))
        .unwrap_or(false)
}

/// Whether this Unix process runs inside WSL.
pub fn is_wsl() -> bool {
    #[cfg(unix)]
    {
        std::env::var_os("WSL_DISTRO_NAME").is_some()
            || std::fs::read_to_string("/proc/sys/kernel/osrelease")
                .map(|s| s.to_lowercase().contains("microsoft"))
                .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Arguments as one shell line (a pane stores its command that way): words that
/// need it are quoted, with single quotes on Unix and `cmd.exe /d /s /c`-safe
/// double quotes on Windows.
pub fn shell_join<S: AsRef<str>>(args: &[S]) -> String {
    let joined = args
        .iter()
        .map(|a| {
            let a = a.as_ref();
            if cfg!(windows) {
                quote_win(a)
            } else if !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c)) {
                a.to_string()
            } else {
                format!("'{}'", a.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    // `cmd.exe /d /s /c` strips the first and last `"` when a line both starts
    // and ends with `"`. Wrapping any quote-leading line in an extra pair ensures
    // `/s` strips only the outer wrapper.
    if cfg!(windows) && joined.starts_with('"') {
        format!("\"{joined}\"")
    } else {
        joined
    }
}

/// Quote one argument for Windows `cmd.exe /d /s /c` + Win32 `CommandLineToArgvW`.
fn quote_win(a: &str) -> String {
    if !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || "_@+=:,./-\\".contains(c)) {
        return a.to_string();
    }
    let mut out = String::with_capacity(a.len() + 2);
    out.push('"');
    let mut slashes = 0usize;
    for c in a.chars() {
        match c {
            '\\' => {
                slashes += 1;
                out.push('\\');
            }
            '"' => {
                // Double preceding backslashes so Win32 argv keeps them literal,
                // then emit `""` (literal `"` in Win32 argv, balanced quotes in cmd.exe).
                for _ in 0..slashes {
                    out.push('\\');
                }
                slashes = 0;
                out.push_str("\"\"");
            }
            '%' => {
                // Close quote, escape `%` with `^%` so cmd.exe skips env expansion, reopen.
                slashes = 0;
                out.push_str("\"^%\"");
            }
            _ => {
                slashes = 0;
                out.push(c);
            }
        }
    }
    // Trailing backslashes before the closing `"` must be doubled for Win32 argv.
    for _ in 0..slashes {
        out.push('\\');
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_join_quotes_only_what_needs_it() {
        assert_eq!(shell_join(&["nvim", "-c", "a/b.rs"]), "nvim -c a/b.rs");
        if cfg!(windows) {
            assert_eq!(shell_join(&["echo", "a b", ""]), r#"echo "a b" """#);
            assert_eq!(
                shell_join(&[r"C:\Program Files\Neovim\bin\nvim.exe", "a b"]),
                r#"""C:\Program Files\Neovim\bin\nvim.exe" "a b"""#
            );
            assert_eq!(shell_join(&["echo", "%OS%"]), r#"echo ""^%"OS"^%"""#);
            assert_eq!(shell_join(&["echo", r#"a\b\"c\"#]), r#"echo "a\b\\""c\\""#);
        } else {
            assert_eq!(shell_join(&["echo", "a b", "", "it's", "$HOME;ls"]), r#"echo 'a b' '' 'it'\''s' '$HOME;ls'"#);
        }
    }

    #[cfg(windows)]
    #[test]
    fn shell_join_roundtrips_through_cmd_s_c() {
        use std::os::windows::process::CommandExt;
        // Run `cmd.exe /d /s /c` on a quoted executable path with spaces and tricky args,
        // then inspect the exact Win32 argv received by the child process.
        let line = shell_join(&[
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Environment]::GetCommandLineArgs() | Select-Object -Skip 5; #",
            "a b",
            "%OS%",
            r#"c"d"#,
            r"e\f\",
        ]);
        let out = std::process::Command::new("cmd.exe")
            .raw_arg(format!("/d /s /c {line}"))
            .output()
            .unwrap();
        assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
        let got: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect();
        assert_eq!(got, vec!["a b", "%OS%", r#"c"d"#, r"e\f\"]);
    }

    #[test]
    fn verbatim_prefix_is_stripped_only_when_safe() {
        assert_eq!(strip_verbatim(r"\\?\C:\Users\me\my proj"), r"C:\Users\me\my proj");
        assert_eq!(strip_verbatim(r"\\?\c:"), "c:");
        assert_eq!(strip_verbatim(r"\\?\UNC\srv\share\x"), r"\\srv\share\x");
        assert_eq!(strip_verbatim(r"\\?\Volume{1234}\x"), r"\\?\Volume{1234}\x");
        assert_eq!(strip_verbatim(r"\\?\C:x"), r"\\?\C:x");
        assert_eq!(strip_verbatim("/home/me"), "/home/me");
        assert_eq!(strip_verbatim(r"C:\plain"), r"C:\plain");
    }

    #[test]
    fn explicit_xdg_wins_then_windows_dir() {
        let s = |v: &str| Some(OsString::from(v));
        assert_eq!(base_dir(s("/x"), s("/w"), ".config"), PathBuf::from("/x"));
        if cfg!(windows) {
            assert_eq!(base_dir(None, s("/w"), ".config"), PathBuf::from("/w"));
            assert_eq!(base_dir(s(""), s("/w"), ".config"), PathBuf::from("/w"));
        } else {
            assert!(base_dir(None, s("/w"), ".config").ends_with(".config"));
        }
    }

    #[test]
    fn program_name_handles_both_separators() {
        assert_eq!(program_name("/usr/bin/nvim"), "nvim");
        assert_eq!(program_name(r"C:\tools\nvim.exe"), "nvim.exe");
        assert_eq!(program_name("nvim"), "nvim");
    }

    #[cfg(windows)]
    #[test]
    fn canonical_has_no_verbatim_prefix() {
        let c = canonical(&std::env::temp_dir()).unwrap();
        assert!(!c.starts_with(r"\\?\"), "{c}");
        assert!(c.as_bytes()[1] == b':', "{c}");
    }

    #[cfg(windows)]
    #[test]
    fn expand_home_takes_backslash() {
        let home = home_dir().unwrap();
        assert_eq!(expand_home(r"~\a\b"), home.join(r"a\b"));
        assert_eq!(expand_home("~"), home);
        assert_eq!(expand_home("~x"), PathBuf::from("~x"));
    }
}
