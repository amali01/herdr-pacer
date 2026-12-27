//! One-command setup, idempotent, with a timestamped backup of each file it
//! touches: wraps the Claude statusLine, puts the sidebar bar rows and the dock
//! key in config.toml, reloads Herdr, and restarts the docks.

use crate::{context, dock, herdr, settings};
use serde_json::json;
use std::path::PathBuf;
use toml_edit::{value, Array, ArrayOfTables, DocumentMut, Item, Table, TableLike};

const TOGGLE: &str = "herdr-pacer.dock-toggle";
const SUBAGENTS: &str = "herdr-pacer.subagents-toggle";

pub(crate) fn config_path() -> PathBuf {
    std::env::var_os("HERDR_CONFIG_PATH").map(PathBuf::from).unwrap_or_else(|| crate::usage::xdg("XDG_CONFIG_HOME", ".config").join("herdr/config.toml"))
}

/// The table at `path`, made when missing. Written as a block or inline, it
/// stays as the user has it.
fn table<'a>(doc: &'a mut DocumentMut, path: &[&str]) -> Result<&'a mut dyn TableLike, String> {
    let mut t: &mut dyn TableLike = doc.as_table_mut();
    for key in path {
        if !t.contains_key(key) {
            let mut new = Table::new();
            new.set_implicit(true);
            t.insert(key, Item::Table(new));
        }
        t = t.get_mut(key).and_then(Item::as_table_like_mut).ok_or_else(|| format!("config.toml: `{key}` is not a table"))?;
    }
    Ok(t)
}

/// The tables of a list, written as `[[blocks]]` or as an inline array.
fn listed(list: &Item) -> Vec<&dyn TableLike> {
    let inline = list.as_array().into_iter().flatten().filter_map(|v| v.as_inline_table()).map(|t| t as &dyn TableLike);
    let blocks = list.as_array_of_tables().into_iter().flatten().map(|t| t as &dyn TableLike);
    inline.chain(blocks).collect()
}

/// Adds a table to such a list, in the form the list has.
fn add(list: &mut Item, entry: Table) {
    if let Some(blocks) = list.as_array_of_tables_mut() {
        blocks.push(entry);
    } else if let Some(inline) = list.as_array_mut() {
        inline.push(entry.into_inline_table());
    }
}

fn command_of(entry: &dyn TableLike) -> &str {
    entry.get("command").and_then(Item::as_str).unwrap_or_default()
}

fn keys_of(item: &Item) -> Vec<String> {
    match item {
        i if i.is_str() => vec![i.as_str().unwrap_or_default().into()],
        i => i.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect(),
    }
}

/// Everything setup changes in config.toml, reported line by line.
fn patch(doc: &mut DocumentMut) -> Result<Vec<String>, String> {
    let mut notes: Vec<String> = vec![];

    // the bar rows under each agent, and the tab bar commands
    notes.push(format!("sidebar bar rows: {}", put_rows(doc)?));
    let (keys, exe) = tabbar_wanted();
    if put_tabbar(doc, &keys, exe.as_deref())? {
        notes.push("tab bar: updated".into());
    }

    // prefix+u (or U) shows or hides the dock.
    let keys = table(doc, &["keys"])?;
    if !keys.contains_key("command") {
        keys.insert("command", Item::ArrayOfTables(ArrayOfTables::new()));
    }
    let commands = keys.get_mut("command").filter(|c| c.is_array() || c.is_array_of_tables()).ok_or("config.toml: `keys.command` is not a list")?;
    let bound = listed(commands).iter().any(|t| command_of(*t) == TOGGLE);
    if !bound {
        let mut t = Table::new();
        t["key"] = value(Array::from_iter(["prefix+u", "prefix+shift+u"]));
        t["type"] = value("plugin_action");
        t["command"] = value(TOGGLE);
        t["description"] = value("show or hide the usage dock");
        add(commands, t);
        notes.push("bound prefix+u / prefix+U to show or hide the dock".into());
    } else {
        notes.push("dock key already bound".into());
    }

    // prefix+a shows or hides Claude's subagents, unless the user has it
    let taken = listed(commands).iter().any(|t| t.get("key").map(keys_of).unwrap_or_default().contains(&"prefix+a".to_string()));
    let bound = listed(commands).iter().any(|t| command_of(*t) == SUBAGENTS);
    match bound {
        true => notes.push("subagents key already bound".into()),
        false if taken => notes.push("prefix+a is yours: subagents key left unbound".into()),
        false => {
            let mut t = Table::new();
            t["key"] = value("prefix+a");
            t["type"] = value("plugin_action");
            t["command"] = value(SUBAGENTS);
            t["description"] = value("show or hide Claude's subagents in the Agents list");
            add(commands, t);
            notes.push("bound prefix+a to show or hide Claude's subagents".into());
        }
    }
    Ok(notes)
}

/// Sets `[ui.sidebar.agents] rows` for the saved layout: added, updated or
/// unchanged.
fn put_rows(doc: &mut DocumentMut) -> Result<&'static str, String> {
    let snippet: DocumentMut = context::rows_toml(&settings::load(), &crate::theme::current()).parse().expect("generated rows are TOML");
    let rows = snippet["ui"]["sidebar"]["agents"]["rows"].clone();
    let agents = table(doc, &["ui", "sidebar", "agents"])?;
    Ok(match agents.get("rows") {
        Some(r) if r.to_string().trim() == rows.to_string().trim() => "unchanged",
        had => {
            let verb = if had.is_some() { "updated" } else { "added" };
            agents.insert("rows", rows);
            verb
        }
    })
}

/// A tab bar command of ours, told apart from the user's own entries.
fn is_ours(entry: &dyn TableLike) -> bool {
    command_of(entry).contains("herdr-pacer") && command_of(entry).contains(" tabbar ")
}

/// `[ui] tab_bar_right`: a command per agent in `keys`, in the chosen order,
/// while any agent is on in the tab bar settings, none while all are off.
/// Entries of the user's own (zoom, a clock, other widgets) stay as they are,
/// in their order; ours go last. Whether anything changed.
fn put_tabbar(doc: &mut DocumentMut, keys: &[&str], exe: Option<&std::path::Path>) -> Result<bool, String> {
    let ui = table(doc, &["ui"])?;
    let bin = exe.map(|e| context::quote(&e.to_string_lossy()));
    let want: Vec<String> = bin.iter().flat_map(|bin| keys.iter().map(move |key| format!("{bin} tabbar {key}"))).collect();
    let have: Vec<&str> = ui.get("tab_bar_right").map(listed).unwrap_or_default().into_iter().filter(|t| is_ours(*t)).map(command_of).collect();
    if have == want {
        return Ok(false);
    }
    if !ui.contains_key("tab_bar_right") {
        ui.insert("tab_bar_right", value(Array::new()));
    }
    let list = ui.get_mut("tab_bar_right").expect("put there above");
    let left = if let Some(blocks) = list.as_array_of_tables_mut() {
        blocks.retain(|t| !is_ours(t));
        blocks.len()
    } else if let Some(inline) = list.as_array_mut() {
        inline.retain(|v| !v.as_inline_table().is_some_and(|t| is_ours(t)));
        inline.len()
    } else {
        return Err("config.toml: `ui.tab_bar_right` is not a list".into());
    };
    for command in &want {
        let mut entry = Table::new();
        entry["type"] = value("command");
        entry["command"] = value(command);
        entry["interval_seconds"] = value(30);
        entry["timeout_seconds"] = value(3);
        add(list, entry);
    }
    if left + want.len() == 0 {
        ui.remove("tab_bar_right");
    }
    Ok(true)
}

/// The agent keys for the tab bar commands, in order; none while the tab bar
/// view is off.
fn tabbar_wanted() -> (Vec<&'static str>, Option<PathBuf>) {
    let s = settings::load();
    let keys = match s.tab_agents.contains(&true) {
        true => s.agents_in_order().map(|a| a.0).to_vec(),
        false => vec![],
    };
    (keys, std::env::current_exe().ok().and_then(|p| p.canonicalize().ok()))
}

/// Adds or removes the tab bar commands after the tab bar settings change.
pub fn apply_tabbar() -> Result<(), String> {
    let (keys, exe) = tabbar_wanted();
    rewrite(|doc| put_tabbar(doc, &keys, exe.as_deref()))
}

/// Rewrites the sidebar rows after the layout changes, and reloads Herdr.
pub fn apply_rows() -> Result<(), String> {
    rewrite(|doc| Ok(put_rows(doc)? != "unchanged"))
}

/// Brings an earlier setup's rows and dock key up to this build (upgrades).
pub fn apply_config() -> Result<(), String> {
    rewrite(|doc| {
        let before = doc.to_string();
        patch(doc)?;
        Ok(doc.to_string() != before)
    })
}

/// Whether setup has run here before: config.toml carries our rows or key.
pub fn configured() -> bool {
    std::fs::read_to_string(config_path()).is_ok_and(|t| t.contains("$pacer_") || t.contains("herdr-pacer."))
}

/// Writes config.toml, a backup first. Read back before that: Herdr refuses
/// the whole of a file that does not parse, so such a one is never written.
fn write(path: &std::path::Path, doc: &DocumentMut) -> Result<Option<PathBuf>, String> {
    let text = doc.to_string();
    text.parse::<DocumentMut>().map_err(|e| format!("{}: left as it is, the change would not parse: {e}", path.display()))?;
    let saved = path.exists().then(|| context::backup(path)).flatten();
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(saved)
}

fn rewrite(change: impl FnOnce(&mut DocumentMut) -> Result<bool, String>) -> Result<(), String> {
    let path = config_path();
    let text = context::read_or(&path, "")?;
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("{}: {e}", path.display()))?;
    if change(&mut doc)? {
        write(&path, &doc)?;
        herdr::call("server.reload_config", json!({}))?;
    }
    Ok(())
}

pub fn run() -> Result<(), String> {
    println!("==> 1/3 Claude Code statusLine wrapper");
    for line in context::claude_hook("install")?.lines() {
        println!("    {line}");
    }

    let path = config_path();
    println!("==> 2/3 Herdr config: {}", path.display());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = context::read_or(&path, "# herdr configuration\n")?;
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("{}: {e}", path.display()))?;
    for note in patch(&mut doc)? {
        println!("    {note}");
    }
    if let Some(copy) = write(&path, &doc)? {
        println!("    backup: {}", copy.display());
    }

    println!("==> 3/3 reload Herdr config and dock usage");
    match herdr::call("server.reload_config", json!({})) {
        Ok(_) => {
            println!("    reloaded");
            let _ = crate::tree::view();
            let _ = crate::tree::sync();
            match dock::restart() {
                Ok(true) => println!("    usage docked; where panes of yours would have to step out for it, once you visit the tab"),
                Ok(false) => println!("    the dock is hidden; ctrl+b u brings it back"),
                Err(e) => println!("    could not dock: {e}"),
            }
        }
        Err(e) => println!("    not reloaded: {e} (a herdr started after this reads the config)"),
    }

    let _ = std::fs::write(crate::usage::state_dir().join("version"), crate::upgrade::stamp_now());
    println!();
    println!("done — context bars appear under each Claude session as its status line");
    println!("refreshes, and the 5h and weekly windows sit in a dock along the bottom of");
    println!("every tab: the prefix key then u or U (ctrl+b u) shows or hides it, and");
    println!("its ✕ button hides it.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configures_once_and_stays_put() {
        let _turn = crate::SETTINGS_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let old = r#"# mine
[ui]
sidebar_width = 34

[[keys.command]]
key = "prefix+g"
type = "shell"
command = "lazygit"
"#;
        let mut doc: DocumentMut = old.parse().unwrap();
        patch(&mut doc).unwrap();
        let once = doc.to_string();
        assert!(once.starts_with("# mine"));
        assert!(once.contains(r#"key = ["prefix+u", "prefix+shift+u"]"#) && once.contains(TOGGLE));
        assert!(once.contains("lazygit") && once.contains("$pacer_name"), "rows that every layout has");
        let mut again: DocumentMut = once.parse().unwrap();
        let notes = patch(&mut again).unwrap();
        assert_eq!(again.to_string(), once);
        assert_eq!(notes, ["sidebar bar rows: unchanged", "dock key already bound", "subagents key already bound"]);
        assert!(once.contains(SUBAGENTS));
        let mut mine: DocumentMut = "[[keys.command]]\nkey = \"prefix+a\"\ntype = \"shell\"\ncommand = \"htop\"\n".parse().unwrap();
        assert!(patch(&mut mine).unwrap().contains(&"prefix+a is yours: subagents key left unbound".to_string()));
        assert!(!mine.to_string().contains(SUBAGENTS));
    }

    #[test]
    fn tab_bar_commands_come_and_go_beside_the_users_own() {
        let mut doc: DocumentMut = "[ui]\ntab_bar_right = [{ type = \"zoom\" }, { type = \"datetime\" }]\n".parse().unwrap();
        let exe = std::path::Path::new("/p/it's/herdr-pacer");
        let keys = ["claude", "openai-codex", "opencode-go"];
        assert!(put_tabbar(&mut doc, &keys, Some(exe)).unwrap());
        let on = doc.to_string();
        assert!(on.contains(r#"{ type = "zoom" }, { type = "datetime" }"#), "the user's own come first: {on}");
        assert_eq!(on.matches(" tabbar ").count(), 3);
        assert!(on.contains(r#"'/p/it'\''s/herdr-pacer' tabbar claude"#));
        assert!(on.find("tabbar claude") < on.find("tabbar openai-codex"), "in the chosen order");
        assert!(!put_tabbar(&mut doc, &keys, Some(exe)).unwrap(), "already there");
        assert!(put_tabbar(&mut doc, &[keys[1], keys[0], keys[2]], Some(exe)).unwrap(), "reordered");
        assert!(put_tabbar(&mut doc, &[], Some(exe)).unwrap());
        assert_eq!(doc.to_string().matches("tabbar").count(), 0);
        assert!(doc.to_string().contains("zoom"));
        let mut empty: DocumentMut = "[ui]\n".parse().unwrap();
        assert!(!put_tabbar(&mut empty, &[], Some(exe)).unwrap(), "off, and nothing to remove");
    }

    #[test]
    fn a_custom_dock_key_is_kept() {
        let mut doc: DocumentMut =
            "[[keys.command]]\nkey = \"alt+u\"\ntype = \"plugin_action\"\ncommand = \"herdr-pacer.dock-toggle\"\n"
                .parse()
                .unwrap();
        patch(&mut doc).unwrap();
        assert!(doc.to_string().contains(r#"key = "alt+u""#));
    }
}
