//! Keeps a usage pane docked along the bottom of every tab.
//!
//! Herdr has no pane placement for this and splits one pane at a time, so a
//! dock under several panes side by side takes a detour, in stock calls: all
//! but the first step out into tabs of their own, the dock goes in under that
//! one, and the rest come back to the splits they had. pane.move keeps their
//! processes. Whether it is hidden lives in settings.json.

use crate::herdr::{call, toast, Result};
use crate::settings;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;

const MARK: &str = "herdr-pacer\" dock"; // how a live dock is told from other panes
const LABEL: &str = "usage"; // the manifest pane's title
const FLOOR: f64 = 0.1; // herdr clamps every split ratio to 0.1..0.9

fn hidden() -> bool {
    settings::load().hidden
}

/// The dock's height: its border, a title row, and a row per window shown.
fn rows() -> f64 {
    let windows = settings::load().windows.iter().filter(|&&on| on).count().max(1);
    (3 + windows) as f64
}

/// The plugin checkout: $HERDR_PLUGIN_ROOT, or three levels above
/// target/release/herdr-pacer.
pub fn root() -> PathBuf {
    std::env::var_os("HERDR_PLUGIN_ROOT").map(PathBuf::from).unwrap_or_else(|| {
        let exe = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok()).unwrap_or_default();
        exe.ancestors().nth(3).map(PathBuf::from).unwrap_or_default()
    })
}

// ── layout math (pure; the tests cover it) ──

struct Rect {
    y: i64,
    w: i64,
    h: i64,
}

fn rect(v: &Value) -> Rect {
    let n = |k: &str| v[k].as_i64().unwrap_or(0);
    Rect { y: n("y"), w: n("width"), h: n("height") }
}

fn walk(node: &Value) -> Vec<&Value> {
    match node["type"].as_str() {
        Some("pane") => vec![node],
        None => vec![], // no layout in the reply
        _ => [walk(&node["first"]), walk(&node["second"])].concat(),
    }
}

/// A live dock runs `herdr-pacer dock`. Herdr restores panes without their
/// command, so a restored one is a shell that kept the label and our cwd.
fn is_dock(pane: &Value, root: &str) -> bool {
    match pane["command"].as_array() {
        Some(argv) => {
            let line = argv.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ");
            line.contains(MARK)
        }
        None => pane["label"] == LABEL && pane["cwd"] == root,
    }
}

fn is_split(node: &Value, direction: &str) -> bool {
    node["type"] == "split" && node["direction"] == direction
}

/// What the dock goes under: the last of the rows a layout is split into, while
/// it has `room`, so one of a few lines is not squeezed to nothing.
fn bottom<'a>(node: &'a Value, rects: &HashMap<String, Rect>, room: i64) -> &'a Value {
    let last = &node["second"];
    if is_split(node, "down") && height(last, rects) >= room { bottom(last, rects, room) } else { node }
}

/// How high a part of a layout is.
fn height(node: &Value, rects: &HashMap<String, Rect>) -> i64 {
    let of: Vec<&Rect> = walk(node).iter().filter_map(|p| rects.get(p["pane_id"].as_str()?)).collect();
    of.iter().map(|r| r.y + r.h).max().unwrap_or(0) - of.iter().map(|r| r.y).min().unwrap_or(0)
}

/// The moves that split `node` again as it was, from its first pane alone:
/// (pane, the one it goes beside or under, direction, ratio). A pane `at` does
/// not know has closed; the others close ranks.
fn rebuild(node: &Value, at: &HashMap<String, String>) -> Vec<(String, String, Value, Value)> {
    let first_of = |n: &Value| walk(n).iter().find_map(|p| at.get(p["pane_id"].as_str()?)).cloned();
    if node["type"] != "split" {
        return vec![];
    }
    let here = first_of(&node["second"]).zip(first_of(&node["first"])).map(|(pane, beside)| (pane, beside, node["direction"].clone(), node["ratio"].clone()));
    here.into_iter().chain(rebuild(&node["first"], at)).chain(rebuild(&node["second"], at)).collect()
}

/// The share the panes above keep, so the dock gets `rows` rows.
fn dock_ratio(rows: f64, height: i64) -> f64 {
    1.0 - (rows / height.max(1) as f64).clamp(FLOOR, 1.0 - FLOOR)
}

// ── herdr ──

fn tree(tab: &str) -> Result<Value> {
    Ok(call("layout.export", json!({ "tab_id": tab }))?["layout"].take())
}

/// Where each pane of a layout sits, and the tab's area.
fn geometry(root: &Value) -> Result<(HashMap<String, Rect>, Rect)> {
    let first = walk(root).first().map(|p| p["pane_id"].clone());
    let g = call("pane.layout", json!({ "pane_id": first }))?;
    let panes = g["layout"]["panes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| (p["pane_id"].as_str().unwrap_or_default().to_string(), rect(&p["rect"])))
        .collect();
    Ok((panes, rect(&g["layout"]["area"])))
}

fn tabs() -> Result<Vec<Value>> {
    Ok(call("tab.list", json!({}))?["tabs"].as_array().cloned().unwrap_or_default())
}

/// The tab a hook is about, or the one a command was typed in.
fn event_tab() -> Option<String> {
    let event = crate::herdr::event();
    let data = if event["data"].is_object() { &event["data"] } else { &event };
    let tab = data["tab_id"].as_str().or(data["tab"]["tab_id"].as_str()).map(String::from);
    tab.or_else(|| std::env::var("HERDR_TAB_ID").ok())
}

fn close_docks(tab: &str, keep: Option<&str>) -> Result<()> {
    let root = root().to_string_lossy().into_owned();
    let layout = tree(tab)?;
    for pane in walk(&layout["root"]) {
        let id = pane["pane_id"].as_str().unwrap_or_default();
        if is_dock(pane, &root) && Some(id) != keep {
            call("pane.close", json!({ "pane_id": id }))?;
        }
    }
    Ok(())
}

/// Moves a pane; where it is now, by its id.
fn move_pane(pane: &str, to: Value) -> Result<String> {
    let moved = call("pane.move", json!({ "pane_id": pane, "focus": false, "destination": to }))?["move_result"].take();
    match moved["changed"] == true {
        true => Ok(moved["pane"]["pane_id"].as_str().unwrap_or(pane).to_string()),
        false => Err(format!("pane.move: {pane} stayed where it was")),
    }
}

fn open_dock(tab: &str) -> Result<()> {
    let layout = tree(tab)?;
    let (rects, _) = geometry(&layout["root"])?;
    let under = bottom(&layout["root"], &rects, 3 * rows() as i64);
    // a pane that steps out loses its tab's focus, and giving it back brings
    // the tab into view: behind another, such a tab waits until it is visited
    let steps_out = walk(under).iter().skip(1).any(|p| p["pane_id"] == layout["focused_pane_id"]);
    if steps_out && call("tab.get", json!({ "tab_id": tab }))?["tab"]["focused"] != true {
        return Ok(());
    }
    let mut panes = walk(under).into_iter().filter_map(|p| p["pane_id"].as_str());
    let Some(first) = panes.next() else { return Ok(()) };
    // a pane opens at half its neighbor, and a tab full of programs redraws at
    // that size; a move takes a ratio, so the dock starts in a tab of its own
    // behind this one and comes in at its height
    let opened = call(
        "plugin.pane.open",
        json!({ "plugin_id": "herdr-pacer", "entrypoint": "dock", "placement": "tab", "workspace_id": tab.split(':').next(), "focus": false }),
    )?;
    let dock = opened["plugin_pane"]["pane"]["pane_id"].as_str().unwrap_or_default();
    let beside = |target: &str, split: Value, ratio: Value| json!({ "type": "tab", "tab_id": tab, "target_pane_id": target, "split": split, "ratio": ratio });
    let mut at = HashMap::from([(first.to_string(), first.to_string())]);
    at.extend(panes.filter_map(|p| Some((p.to_string(), move_pane(p, json!({ "type": "new_tab" })).ok()?))));
    let mut done = move_pane(dock, beside(first, json!("down"), json!(dock_ratio(rows(), height(under, &rects))))).map(drop);
    if done.is_err() {
        let _ = call("pane.close", json!({ "pane_id": dock })); // no dock left on its own
    }
    // whatever came of the dock, everyone goes back
    for (pane, target, split, ratio) in rebuild(under, &at) {
        done = move_pane(&pane, beside(&target, split, ratio)).map(drop).and(done);
    }
    if steps_out {
        call("pane.focus", json!({ "pane_id": layout["focused_pane_id"] }))?;
    }
    done
}

/// Gives the dock its height, where it is the last of the tab's rows.
fn size(tab: &str) -> Result<()> {
    let layout = tree(tab)?;
    let (rects, _) = geometry(&layout["root"])?;
    let own_root = root().to_string_lossy().into_owned();
    let (mut node, mut path) = (&layout["root"], vec![]);
    while is_split(node, "down") {
        if is_dock(&node["second"], &own_root) {
            return call("layout.set_split_ratio", json!({ "tab_id": tab, "path": path, "ratio": dock_ratio(rows(), height(node, &rects)) })).map(drop);
        }
        node = &node["second"];
        path.push(true); // the second half
    }
    Ok(())
}

/// Takes out a dock that a tab's first event put in before the tab was known
/// as a subagents tab; after the dock hooks, which wait their turn.
pub fn keep_out(tab: &str) -> Result<()> {
    let _lock = crate::usage::lock("dock.lock", true);
    close_docks(tab, None)
}

/// Resizes every dock to the windows now shown, after a settings change.
pub fn resize_all() -> Result<()> {
    let _lock = crate::usage::lock("dock.lock", true);
    for tab in tabs()? {
        let _ = size(tab["tab_id"].as_str().unwrap_or_default());
    }
    Ok(())
}

/// Adds a dock when the tab has none along its bottom. One already there is
/// left alone, so a size dragged by hand stays and nothing redraws.
fn ensure(tab: &str) -> Result<()> {
    if crate::tree::is_subagents_tab(tab) {
        return Ok(()); // a stack of subagents' views, no work to pace there
    }
    let Ok(layout) = tree(tab) else {
        return Ok(()); // gone already, e.g. a bounce tab
    };
    if layout["zoomed"] == true {
        return Ok(());
    }
    let root = root().to_string_lossy().into_owned();
    let panes = walk(&layout["root"]);
    let found: Vec<&str> = panes.iter().filter(|p| is_dock(p, &root)).filter_map(|p| p["pane_id"].as_str()).collect();
    if !found.is_empty() && panes.len() == 1 {
        return Ok(()); // the dock is the tab's only pane
    }
    let (rects, area) = geometry(&layout["root"])?;
    let live = |id: &str| panes.iter().any(|p| p["pane_id"] == id && p["command"].is_array());
    let keep = found.iter().copied().find(|d| live(d) && rects.get(*d).is_some_and(|r| r.w >= area.w));
    if found.len() > keep.is_some() as usize {
        close_docks(tab, keep)?; // restored shells, duplicates
    }
    if keep.is_none() {
        open_dock(tab)?;
    }
    Ok(())
}

/// Docks every tab it can from here, the one in view first, so none moves when
/// it is visited.
/// A tab opened meanwhile found the lock taken, so the list is read again.
fn ensure_all() -> Result<()> {
    let mut seen: Vec<String> = vec![];
    loop {
        let mut next = tabs()?;
        next.retain(|t| !seen.iter().any(|s| t["tab_id"] == s.as_str()));
        if next.is_empty() {
            return Ok(());
        }
        next.sort_by_key(|t| t["focused"] != true);
        for id in next.iter().filter_map(|t| t["tab_id"].as_str()) {
            let _ = ensure(id); // one tab that will not take it leaves the others theirs
            seen.push(id.into());
        }
    }
}

/// Hides the dock in every tab, or brings it back in all of them.
pub fn toggle() -> Result<()> {
    let _lock = crate::usage::lock("dock.lock", true);
    let hide = !hidden();
    settings::save(&settings::Settings { hidden: hide, ..settings::load() }).inspect_err(|e| toast("herdr-pacer settings not saved", e))?;
    if !hide {
        return ensure_all();
    }
    // the tab we run from goes last: its dock may be the caller (the ✕ button),
    // and closing that pane ends this process
    let here = std::env::var("HERDR_TAB_ID").ok();
    let mut all = tabs()?;
    all.sort_by_key(|t| t["tab_id"].as_str() == here.as_deref());
    for tab in all {
        close_docks(tab["tab_id"].as_str().unwrap_or_default(), None)?;
    }
    Ok(())
}

/// Closes every dock and docks the tabs again, so an upgrade replaces docks
/// still running an older build. False when the dock is hidden.
pub fn restart() -> Result<bool> {
    let _lock = crate::usage::lock("dock.lock", true);
    for tab in tabs()? {
        close_docks(tab["tab_id"].as_str().unwrap_or_default(), None)?;
    }
    if hidden() {
        return Ok(false);
    }
    ensure_all().map(|_| true)
}

/// The tab and workspace hooks, and startup, when a restored session's docks
/// are shells, all replaced at once. Focus events come in bursts,
/// so a busy lock means another copy is already on it.
pub fn ensure_event() -> Result<()> {
    let Some(_lock) = crate::usage::lock("dock.lock", false) else { return Ok(()) };
    if hidden() {
        return Ok(());
    }
    match event_tab() {
        Some(tab) if std::env::var("HERDR_PLUGIN_EVENT").as_deref() != Ok("startup") => ensure(&tab),
        _ => ensure_all(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(direction: &str, ratio: f64, first: Value, second: Value) -> Value {
        json!({ "type": "split", "direction": direction, "ratio": ratio, "first": first, "second": second })
    }

    fn pane(id: &str) -> Value {
        json!({ "type": "pane", "pane_id": id })
    }

    #[test]
    fn a_layout_is_split_again_as_it_was() {
        // a | (b over (c | d)), under e
        let below = split("right", 0.3, pane("a"), split("down", 0.6, pane("b"), split("right", 0.5, pane("c"), pane("d"))));
        let whole = split("down", 0.2, pane("e"), below.clone());
        let at = |ids: &[&str]| ids.iter().map(|i| (i.to_string(), i.to_string())).collect::<HashMap<_, _>>();
        let moves = |ids: &[&str]| rebuild(&below, &at(ids)).into_iter().map(|(p, to, d, r)| format!("{p} {} {to} {r}", d.as_str().unwrap())).collect::<Vec<_>>();
        assert_eq!(moves(&["a", "b", "c", "d"]), ["b right a 0.3", "c down b 0.6", "d right c 0.5"]);
        assert_eq!(moves(&["a", "c", "d"]), ["c right a 0.3", "d right c 0.5"], "b closed meanwhile");
        let rects: HashMap<_, _> = [("e", 0, 8), ("a", 8, 32), ("b", 8, 19), ("c", 27, 13), ("d", 27, 13)].map(|(id, y, h)| (id.to_string(), Rect { y, h, w: 50 })).into();
        assert_eq!(height(&below, &rects), 32);
        assert_eq!(bottom(&whole, &rects, 15), &below, "the row above stays out of it");
        assert_eq!(bottom(&whole, &rects, 33), &whole, "unless the last one is too low");
        assert!((dock_ratio(5.0, 40) - 0.875).abs() < 1e-9 && (dock_ratio(5.0, 80) - 0.9).abs() < 1e-9);
    }

    #[test]
    fn telling_docks_apart() {
        let live = json!({ "command": ["sh", "-c", "exec \"/p/target/release/herdr-pacer\" dock"] });
        let restored = json!({ "label": LABEL, "cwd": "/p" });
        assert!(is_dock(&live, "/p") && is_dock(&restored, "/p"));
        assert!(!is_dock(&json!({ "label": LABEL, "cwd": "/home" }), "/p"));
        assert!(!is_dock(&json!({ "label": LABEL, "command": ["vim"] }), "/p"));
    }
}
