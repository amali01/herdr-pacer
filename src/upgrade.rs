//! Updating in place.
//!
//! `herdr plugin install` swaps the checkout and rebuilds, but runs nothing of
//! ours afterwards, so the first hook to run a new build migrates whatever the
//! last one left: the statusLine wrapper, the rows and key in config.toml,
//! and docks still running the old build. A stamp of the
//! version it last migrated to makes that a one-time step.
//!
//! `update` is the version-aware install: it compares this build with the
//! version published on GitHub and reinstalls only when that one is newer.

use crate::{context, dock, herdr, setup, usage};
use std::fs;
use std::path::PathBuf;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPO: &str = "amali01/herdr-pacer";

fn stamp() -> PathBuf {
    usage::state_dir().join("version")
}

/// What `stamp()` holds once this build has migrated under this Herdr.
pub fn stamp_now() -> String {
    // the theme too: the rows carry its colors, so a new one rewrites them
    let p = crate::theme::current();
    let theme = [p.subtext0, p.peach, p.yellow, p.red].map(Option::unwrap_or_default).join(",");
    format!("{VERSION} {theme}")
}

/// Once per new build: bring an existing install up to this one. Changes
/// only what an earlier setup put in place, so a fresh install stays for
/// `setup` to do.
pub fn migrate(force: bool) {
    let now = stamp_now();
    if !force && fs::read_to_string(stamp()).is_ok_and(|s| s.trim() == now) {
        return;
    }
    let Some(_lock) = usage::lock("upgrade.lock", false) else { return }; // another hook is on it
    // one that finished while this hook waited to start has done it all
    if !force && fs::read_to_string(stamp()).is_ok_and(|s| s.trim() == now) {
        return;
    }
    // not retried on every hook (each would restart the docks): said once
    let mut failed: Vec<String> = context::claude_hook("refresh").err().into_iter().collect();
    if setup::configured() {
        failed.extend(setup::apply_config().err());
        context::report_all();
        // the rows may lead with the tree now; draw it rather than wait for an event
        let _ = crate::tree::view();
        let _ = crate::tree::sync();
    }
    let _ = dock::restart();
    let _ = fs::write(stamp(), now);
    if !failed.is_empty() {
        let body = format!("{}\nRun `herdr-pacer setup` once it is fixed.", failed.join("\n"));
        let _ = crate::herdr::call("notification.show", serde_json::json!({ "title": "herdr-pacer could not finish updating", "body": body }));
    }
}

// ── update: install only a newer version ──

fn parse(version: &str) -> Vec<u64> {
    version.trim().trim_start_matches('v').split(['.', '-', '+']).map_while(|p| p.parse().ok()).collect()
}

/// Newer, by numeric dotted parts: 0.10.0 is newer than 0.9.9.
pub fn newer(candidate: &str, than: &str) -> bool {
    parse(candidate) > parse(than)
}

/// The version on main. Through the contents API rather than
/// raw.githubusercontent.com, whose CDN serves a file up to five minutes stale
/// — long enough to miss a release that just landed.
fn published() -> Result<String, String> {
    let url = format!("https://api.github.com/repos/{REPO}/contents/herdr-plugin.toml?ref=main");
    let body = ureq::get(&url)
        .timeout(std::time::Duration::from_secs(10))
        .set("Accept", "application/vnd.github.raw")
        .set("User-Agent", "herdr-pacer")
        .call()
        .map_err(|e| format!("could not reach GitHub: {e}"))?
        .into_string()
        .map_err(|e| e.to_string())?;
    version_in(&body)
}

fn version_in(manifest: &str) -> Result<String, String> {
    let manifest: toml_edit::DocumentMut = manifest.parse().map_err(|e| format!("published manifest: {e}"))?;
    manifest.get("version").and_then(|v| v.as_str()).map(String::from).ok_or_else(|| "published manifest has no version".into())
}

pub fn update() -> Result<String, String> {
    let root = dock::root();
    if !root.components().any(|c| c.as_os_str() == "github") {
        return Ok(format!(
            "herdr-pacer {VERSION} is linked from {}; pull and `cargo build --release` there instead",
            root.display()
        ));
    }
    let latest = published()?;
    if !newer(&latest, VERSION) {
        let note = if newer(VERSION, &latest) { " (newer than the published one)" } else { "" };
        return Ok(format!("herdr-pacer {VERSION} is up to date{note}; GitHub has {latest}"));
    }
    let herdr = std::env::var("HERDR_BIN_PATH").unwrap_or_else(|_| "herdr".into());
    let status = std::process::Command::new(&herdr)
        .args(["plugin", "install", REPO, "--yes"])
        .status()
        .map_err(|e| format!("{herdr}: {e}"))?;
    if !status.success() {
        return Err(format!("herdr plugin install failed; {VERSION} is still installed"));
    }
    // the new build migrates now rather than on the next hook
    let _ = std::process::Command::new(root.join("target/release/herdr-pacer")).arg("migrate").status();
    let _ = herdr::call("server.reload_config", serde_json::json!({}));
    Ok(format!("updated herdr-pacer {VERSION} → {latest}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically() {
        assert!(newer("0.7.1", "0.7.0") && newer("0.10.0", "0.9.9") && newer("1.0.0", "0.99"));
        assert!(!newer("0.7.0", "0.7.0") && !newer("0.6.9", "0.7.0") && !newer("v0.7.0", "0.7.0"));
        assert!(newer("0.8.0-rc1", "0.7.9"));
        assert_eq!(version_in("version = \"0.9.0\"").as_deref(), Ok("0.9.0"));
        assert!(version_in("name = \"x\"").is_err(), "said, not a panic");
    }
}
