//! What the dock, the sidebar and the tab bar show, as the settings popup
//! edits it.
//! Stored as settings.json in the plugin's config directory.

use crate::usage::Style;
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;

pub const AGENTS: [(&str, &str); 3] = [("openai-codex", "Codex"), ("claude", "Claude"), ("opencode-go", "OpenCode")];
pub const WINDOWS: [(&str, &str); 3] = [("5h", "5h"), ("week", "Weekly"), ("month", "Monthly")];
/// Sidebar metrics: settings key, token prefix, row label.
pub const METRICS: [(&str, &str, &str); 3] = [("context", "ctx", "ctx"), ("5h", "5h", "5h"), ("week", "wk", "wk")];

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub hidden: bool,
    /// The agents in the order the dock, the popup and the tab bar list them,
    /// as indexes into `AGENTS`.
    pub order: [usize; 3],
    /// Dock: agents and windows shown, and how its bars are drawn — a style
    /// and its size (1–3; see `Style`).
    pub agents: [bool; 3],
    pub windows: [bool; 3],
    pub dock_style: Style,
    pub dock_size: u8,
    /// Sidebar: metrics shown under each agent, one row each or all on one.
    pub metrics: [bool; 3],
    pub one_line: bool,
    /// Sidebar: a style, None for the numbers alone.
    pub sidebar_style: Option<Style>,
    pub sidebar_size: u8,
    /// Each Claude subagent its own pane, listed under its agent (tree.rs);
    /// off until asked for, since it opens a tab.
    pub subagent_panes: bool,
    /// The agent's account in the tree as stored, not in superscript.
    pub plain_account: bool,
    /// Tab bar: agents with a segment (none: the view is off), windows shown,
    /// and a style, None for the numbers alone.
    pub tab_agents: [bool; 3],
    pub tab_windows: [bool; 3],
    pub tab_style: Option<Style>,
    pub tab_size: u8,
    /// Claude config dirs to show besides the default, as CLAUDE_CONFIG_DIR
    /// names them. Sessions add theirs on their own; these need no session.
    pub claude_dirs: Vec<String>,
    /// Usage levels: the boundaries of warn, hot and crit in percent, and the
    /// colours of ok, warn, hot and crit as `#rrggbb` (usage::bucket, tui).
    pub levels: [u32; 3],
    pub colors: [String; 4],
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            hidden: false,
            order: [0, 1, 2],
            agents: [true; 3],
            windows: [true, true, false],
            dock_style: Style::Dots,
            dock_size: 2,
            metrics: [true, false, false],
            one_line: false,
            sidebar_style: Some(Style::Dots),
            sidebar_size: 2,
            subagent_panes: false,
            plain_account: false,
            tab_agents: [false; 3],
            tab_windows: [true, true, false],
            tab_style: Some(Style::Dots),
            tab_size: 2,
            claude_dirs: vec![],
            levels: [50, 70, 90],
            colors: ["#00af50", "#ffb055", "#e6c800", "#ff5555"].map(String::from),
        }
    }
}

pub fn dir() -> PathBuf {
    std::env::var_os("HERDR_PLUGIN_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| {
        std::env::var_os("XDG_CONFIG_HOME")
            .map_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config"), PathBuf::from)
            .join("herdr/plugins/config/herdr-pacer")
    })
}

pub fn path() -> PathBuf {
    dir().join("settings.json")
}

fn flags<const N: usize>(v: &Value, keys: [&str; N], default: [bool; N]) -> [bool; N] {
    let mut out = default;
    for (i, k) in keys.iter().enumerate() {
        if let Some(b) = v[k].as_bool() {
            out[i] = b;
        }
    }
    out
}

/// A section's size; saved as "size", or "dots" by 0.8 and before.
fn size(v: &Value, default: u8) -> u8 {
    v["size"].as_u64().or(v["dots"].as_u64()).map_or(default, |d| d.clamp(1, 3) as u8)
}

fn style(v: &Value, default: Style) -> Style {
    v["style"].as_str().and_then(Style::from_name).unwrap_or(default)
}

/// Three ascending boundaries in 0–100; anything else keeps the defaults.
fn levels(v: &Value, default: [u32; 3]) -> [u32; 3] {
    // map, not filter: one entry that is not a number spoils the whole list
    let at: Option<Vec<u64>> = v.as_array().map(|a| a.iter().map(Value::as_u64).collect()).unwrap_or_default();
    match at.as_deref() {
        Some(&[a, b, c]) if a < b && b < c && c <= 100 => [a as u32, b as u32, c as u32],
        _ => default,
    }
}

/// Four `#rrggbb` colours; anything else keeps the defaults.
fn colors(v: &Value, default: [String; 4]) -> [String; 4] {
    let hex = |c: &str| c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|h| h.is_ascii_hexdigit());
    let given: Option<Vec<&str>> = v.as_array().map(|a| a.iter().map(Value::as_str).collect()).unwrap_or_default();
    match given.as_deref() {
        Some(&[a, b, c, d]) if [a, b, c, d].iter().all(|x| hex(x)) => [a, b, c, d].map(String::from),
        _ => default,
    }
}

/// The red, green and blue of a `#rrggbb` colour that `colors` has checked.
pub fn rgb(hex: &str) -> (u8, u8, u8) {
    let part = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0);
    (part(1), part(3), part(5))
}

pub fn load() -> Settings {
    let d = Settings::default();
    let read = |p: PathBuf| fs::read_to_string(p).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok());
    let Some(v) = read(path()) else {
        // before the settings popup, dock.json held only whether it was hidden
        let hidden = read(dir().join("dock.json")).is_some_and(|v| v["hidden"] == true);
        return Settings { hidden, ..d };
    };
    Settings {
        hidden: v["hidden"].as_bool().unwrap_or(false),
        order: order(&v["order"]),
        agents: flags(&v["dock"]["agents"], AGENTS.map(|a| a.0), d.agents),
        windows: flags(&v["dock"]["windows"], WINDOWS.map(|w| w.0), d.windows),
        dock_style: style(&v["dock"], d.dock_style),
        dock_size: size(&v["dock"], d.dock_size),
        metrics: flags(&v["sidebar"]["show"], METRICS.map(|m| m.0), d.metrics),
        one_line: v["sidebar"]["layout"] == "line",
        sidebar_style: match v["sidebar"]["style"].as_str() {
            Some("numbers") => None,
            _ => Some(style(&v["sidebar"], Style::Dots)),
        },
        sidebar_size: size(&v["sidebar"], d.sidebar_size),
        subagent_panes: v["sidebar"]["subagent_panes"] == true,
        plain_account: v["sidebar"]["account"] == "plain",
        tab_agents: flags(&v["tabbar"]["agents"], AGENTS.map(|a| a.0), d.tab_agents),
        tab_windows: flags(&v["tabbar"]["windows"], WINDOWS.map(|w| w.0), d.tab_windows),
        // 0.8 saved the numbers alone as zero dots
        tab_style: match (v["tabbar"]["style"].as_str(), v["tabbar"]["dots"].as_u64()) {
            (Some("numbers"), _) | (None, Some(0)) => None,
            _ => Some(style(&v["tabbar"], Style::Dots)),
        },
        tab_size: size(&v["tabbar"], d.tab_size),
        claude_dirs: v["claude"]["config_dirs"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect(),
        levels: levels(&v["levels"]["at"], d.levels),
        colors: colors(&v["levels"]["colors"], d.colors),
    }
}

/// Saved as agent keys; unknown or repeated keys are dropped and the missing
/// agents follow in their default order.
fn order(v: &Value) -> [usize; 3] {
    let mut out: Vec<usize> = vec![];
    for key in v.as_array().into_iter().flatten().filter_map(Value::as_str) {
        if let Some(i) = AGENTS.iter().position(|a| a.0 == key).filter(|i| !out.contains(i)) {
            out.push(i);
        }
    }
    out.extend((0..AGENTS.len()).filter(|i| !out.contains(i)).collect::<Vec<_>>());
    [out[0], out[1], out[2]]
}

impl Settings {
    /// `AGENTS` in the chosen order.
    pub fn agents_in_order(&self) -> [(&'static str, &'static str); 3] {
        self.order.map(|i| AGENTS[i])
    }
}

fn object<const N: usize>(keys: [&str; N], values: [bool; N]) -> Value {
    Value::Object(keys.iter().zip(values).map(|(k, v)| (k.to_string(), json!(v))).collect())
}

pub fn save(s: &Settings) -> Result<(), String> {
    let mut v = json!({
        "hidden": s.hidden,
        "order": s.agents_in_order().map(|a| a.0),
        "dock": {
            "agents": object(AGENTS.map(|a| a.0), s.agents),
            "windows": object(WINDOWS.map(|w| w.0), s.windows),
            "style": s.dock_style.name(),
            "size": s.dock_size,
        },
        "sidebar": {
            "show": object(METRICS.map(|m| m.0), s.metrics),
            "layout": if s.one_line { "line" } else { "rows" },
            "style": s.sidebar_style.map_or("numbers", Style::name),
            "size": s.sidebar_size,
            "subagent_panes": s.subagent_panes,
            "account": if s.plain_account { "plain" } else { "tiny" },
        },
        "tabbar": {
            "agents": object(AGENTS.map(|a| a.0), s.tab_agents),
            "windows": object(WINDOWS.map(|w| w.0), s.tab_windows),
            "style": s.tab_style.map_or("numbers", Style::name),
            "size": s.tab_size,
        },
    });
    v["levels"] = json!({ "at": s.levels, "colors": s.colors });
    if !s.claude_dirs.is_empty() {
        v["claude"] = json!({ "config_dirs": s.claude_dirs });
    }
    let body = serde_json::to_string_pretty(&v).unwrap_or_default() + "\n";
    fs::create_dir_all(dir())
        .and_then(|_| crate::usage::write_atomic(&path(), body.as_bytes()))
        .map_err(|e| format!("could not save {}: {e}", path().display()))
}

/// Changes whenever the settings are saved, so a dock can notice.
pub fn stamp() -> Option<std::time::SystemTime> {
    fs::metadata(path()).and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_fills_gaps() {
        let _turn = crate::SETTINGS_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("herdr-pacer-settings-{}", std::process::id()));
        std::env::set_var("HERDR_PLUGIN_CONFIG_DIR", &dir);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(load(), Settings::default());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("dock.json"), r#"{"hidden": true}"#).unwrap();
        assert!(load().hidden, "an older dock.json carries over");
        let s = Settings {
            order: [1, 0, 2],
            agents: [false, true, true],
            dock_style: Style::Blocks,
            dock_size: 3,
            metrics: [true, true, false],
            one_line: true,
            sidebar_style: Some(Style::Slants),
            subagent_panes: true,
            tab_agents: [true, false, true],
            tab_style: None,
            plain_account: true,
            claude_dirs: vec!["~/.claude-2".into()],
            levels: [25, 60, 95],
            colors: ["#0a0b0c".into(), "#0a0b0d".into(), "#0a0b0e".into(), "#0a0b0f".into()],
            ..load()
        };
        save(&s).unwrap();
        assert_eq!(load(), s);
        fs::write(path(), r#"{"dock": {"dots": 9}}"#).unwrap();
        assert_eq!((load().dock_size, load().windows), (3, Settings::default().windows));
        // what 0.8 saved: sizes as "dots", the tab bar's numbers as zero dots
        fs::write(path(), r#"{"sidebar": {"dots": 1}, "tabbar": {"dots": 0}}"#).unwrap();
        let old = load();
        assert_eq!((old.sidebar_style, old.sidebar_size, old.tab_style), (Some(Style::Dots), 1, None));
        fs::write(path(), r#"{"sidebar": {"style": "numbers"}}"#).unwrap();
        assert_eq!(load().sidebar_style, None, "numbers: the percentages alone");
        save(&load()).unwrap();
        assert!(fs::read_to_string(path()).unwrap().contains(r#""style": "numbers""#), "saved back as numbers");
        fs::write(path(), r#"{"sidebar": {"size": 2}}"#).unwrap();
        assert_eq!(load().sidebar_style, Some(Style::Dots), "no style saved: dots");
        fs::write(path(), r#"{"sidebar": {"account": "bogus"}}"#).unwrap();
        assert!(!load().plain_account, "anything but plain is tiny");
        fs::write(path(), r#"{"order": ["claude", "nope", "claude"]}"#).unwrap();
        assert_eq!(load().order, [1, 0, 2], "unknown and repeated keys dropped, the rest follow");
        let _ = fs::remove_dir_all(&dir);
        fs::write(&dir, "a file where the directory goes").unwrap();
        assert!(save(&s).is_err(), "a save that fails says so");
        let _ = fs::remove_file(&dir);
        std::env::remove_var("HERDR_PLUGIN_CONFIG_DIR");
    }

    #[test]
    fn bad_levels_and_colors_fall_back_as_a_whole() {
        let _turn = crate::SETTINGS_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("herdr-pacer-levels-{}", std::process::id()));
        std::env::set_var("HERDR_PLUGIN_CONFIG_DIR", &dir);
        fs::create_dir_all(&dir).unwrap();
        let d = Settings::default();
        for bad in [r##"[70,50,90]"##, r##"[50,50,90]"##, r##"[10,20]"##, r##"[50,70,101]"##, r##"["50",70,90]"##, r##"[10,"x",20,30]"##] {
            fs::write(path(), format!(r##"{{"levels": {{"at": {bad}}}}}"##)).unwrap();
            assert_eq!(load().levels, d.levels, "{bad}");
        }
        for bad in [
            r##"["#00af50","#ffb055","#e6c800"]"##,
            r##"["red","#ffb055","#e6c800","#ff5555"]"##,
            r##"["#12345","#ffb055","#e6c800","#ff5555"]"##,
            r##"["#gggggg","#ffb055","#e6c800","#ff5555"]"##,
            r##"["#0a0b0c",5,"#0a0b0d","#0a0b0e","#0a0b0f"]"##,
        ] {
            fs::write(path(), format!(r##"{{"levels": {{"colors": {bad}}}}}"##)).unwrap();
            assert_eq!(load().colors, d.colors, "{bad}");
        }
        fs::write(path(), r##"{"levels": {"colors": ["#FFAA00","#ffb055","#e6c800","#ff5555"]}}"##).unwrap();
        assert_eq!(load().colors[0], "#FFAA00", "upper-case hex is accepted");
        let _ = fs::remove_dir_all(&dir);
        std::env::remove_var("HERDR_PLUGIN_CONFIG_DIR");
    }
}
