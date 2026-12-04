//! Tell the person an agent needs them: terminal bell plus a desktop
//! notification when one is available (notify-send, or a Windows toast on Windows and WSL).

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    #[cfg_attr(windows, allow(dead_code))]
    NotifySend,
    /// A PowerShell toast; under WSL the text needs `WSLENV` to cross over.
    Toast,
    None,
}

fn backend() -> Backend {
    static B: OnceLock<Backend> = OnceLock::new();
    *B.get_or_init(|| {
        if std::env::var_os("HIERO_NO_NOTIFY").is_some() {
            Backend::None
        } else {
            detect()
        }
    })
}

#[cfg(windows)]
fn detect() -> Backend {
    Backend::Toast
}

#[cfg(unix)]
fn detect() -> Backend {
    if on_path("notify-send") {
        Backend::NotifySend
    } else if is_wsl() && on_path("powershell.exe") {
        Backend::Toast
    } else {
        Backend::None
    }
}

#[cfg(unix)]
fn on_path(cmd: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file()))
        .unwrap_or(false)
}

#[cfg(unix)]
fn is_wsl() -> bool {
    std::env::var_os("WSL_DISTRO_NAME").is_some()
        || std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|s| s.to_lowercase().contains("microsoft"))
            .unwrap_or(false)
}

pub struct Alert {
    /// blocked, error, done, exited or failed (for `[notify] on`).
    pub what: String,
    pub title: String,
    pub body: String,
}

/// Alerts that arrive together (several agents finishing at once) as one
/// notification: one bell, one toast process instead of one each.
pub fn alert_all(alerts: Vec<Alert>) {
    if let Some(a) = merge(alerts, |w| crate::config::get().notify.wants(w)) {
        alert(&a.what, &a.title, &a.body);
    }
}

/// The wanted alerts as one; `None` when none is wanted.
fn merge(mut alerts: Vec<Alert>, wants: impl Fn(&str) -> bool) -> Option<Alert> {
    alerts.retain(|a| wants(&a.what));
    if alerts.len() <= 1 {
        return alerts.pop();
    }
    Some(Alert {
        what: alerts[0].what.clone(),
        title: format!("Hiero: {} workspaces", alerts.len()),
        body: alerts.iter().map(|a| a.body.as_str()).collect::<Vec<_>>().join("\n"),
    })
}

/// Ring the bell and show a notification, as `[notify]` allows, for an
/// alert of kind `what` (blocked, done, …). Never blocks.
pub fn alert(what: &str, title: &str, body: &str) {
    let cfg = &crate::config::get().notify;
    if !cfg.wants(what) {
        return;
    }
    if cfg.bell {
        let mut out = std::io::stdout();
        let _ = out.write_all(b"\x07");
        let _ = out.flush();
    }
    if !cfg.desktop {
        return;
    }
    let spawned = match backend() {
        Backend::NotifySend => Command::new("notify-send")
            .args(["--app-name=hiero", title, body])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn(),
        Backend::Toast => {
            let mut cmd = Command::new("powershell.exe");
            cmd.args(["-NoProfile", "-NonInteractive", "-Command", TOAST_PS])
                // Text goes through the environment so nothing needs escaping.
                .env("HIERO_TOAST_TITLE", title)
                .env("HIERO_TOAST_BODY", body)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            if !cfg!(windows) {
                cmd.env("WSLENV", "HIERO_TOAST_TITLE:HIERO_TOAST_BODY");
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            }
            cmd.spawn()
        }
        Backend::None => return,
    };
    if let Ok(mut child) = spawned {
        // Reap it in the background so it doesn't linger as a zombie.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

const TOAST_PS: &str = r#"
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null
$t = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02)
$x = $t.GetElementsByTagName('text')
$x.Item(0).AppendChild($t.CreateTextNode($env:HIERO_TOAST_TITLE)) > $null
$x.Item(1).AppendChild($t.CreateTextNode($env:HIERO_TOAST_BODY)) > $null
$app = '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe'
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($app).Show([Windows.UI.Notifications.ToastNotification]::new($t))
"#;

#[cfg(test)]
mod tests {
    use super::{Alert, merge};

    fn a(what: &str, body: &str) -> Alert {
        Alert { what: what.into(), title: body.into(), body: body.into() }
    }

    #[test]
    fn alerts_together_make_one_notification() {
        let wants = |w: &str| w != "exited";
        assert!(merge(vec![a("exited", "x")], wants).is_none());
        assert_eq!(merge(vec![a("done", "p › w is done"), a("exited", "x")], wants).unwrap().title, "p › w is done");
        let m = merge(vec![a("done", "p › a is done"), a("blocked", "p › b needs you")], wants).unwrap();
        assert_eq!((m.title.as_str(), m.body.as_str()), ("Hiero: 2 workspaces", "p › a is done\np › b needs you"));
    }
}
