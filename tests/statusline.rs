use std::io::Write;
use std::process::{Command, Stdio};

/// Runs `herdr-pacer statusline` in a sandbox: only PATH, HOME and config/state dirs
/// inside a fresh temp dir, so no real Claude or herdr config is read or written.
fn run_statusline(inner: Option<&str>) -> (String, bool) {
    let dir = std::env::temp_dir().join(format!(
        "herdr-pacer-statusline-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_herdr-pacer"));
    cmd.arg("statusline").env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("HERDR_PLUGIN_CONFIG_DIR", dir.join("config/herdr-pacer"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("HERDR_PACER_STATE_DIR", dir.join("state/herdr-pacer"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(inner) = inner {
        cmd.env("HERDR_PACER_STATUSLINE", inner);
    }
    let mut child = cmd.spawn().unwrap();
    child.stdin.take().unwrap().write_all(br#"{"context_window":{"used_percentage":42}}"#).unwrap();
    let out = child.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (String::from_utf8_lossy(&out.stdout).into_owned(), out.status.success())
}

#[test]
fn prints_nothing_when_there_is_nothing_to_wrap() {
    let (stdout, ok) = run_statusline(None);
    assert_eq!(stdout, "");
    assert!(ok);
}

#[test]
fn wrapped_command_output_still_printed() {
    let (stdout, ok) = run_statusline(Some("echo wrapped"));
    assert_eq!(stdout.trim_end(), "wrapped");
    assert!(ok);
}
