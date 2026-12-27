//! Keeps a usage pane docked along the bottom of every tab.
//!
//! Herdr has no pane placement for this and splits one pane at a time, so a
//! dock under several panes side by side takes a detour, in stock calls: it
//! goes in under the first, the others step out into tabs of their own, so the
//! two span the tab, and come back to the splits they had. pane.move keeps
//! their processes. Only the tab in view is taken apart like that; behind it a
//! dock goes in where no pane of the user's has to move. Whether it is hidden
//! lives in settings.json.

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
/// (pane, the one it goes beside or under, direction, ratio).
fn rebuild(node: &Value) -> Vec<(&str, &str, &Value, &Value)> {
    let first_of = |n| walk(n).first().and_then(|p| p["pane_id"].as_str());
    if node["type"] != "split" {
        return vec![];
    }
    let here = first_of(&node["second"]).zip(first_of(&node["first"])).map(|(pane, beside)| (pane, beside, &node["direction"], &node["ratio"]));
    here.into_iter().chain(rebuild(&node["first"])).chain(rebuild(&node["second"])).collect()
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

/// The tab the user is looking at.
fn in_view() -> Result<Option<String>> {
    Ok(tabs()?.iter().find(|t| t["focused"] == true).and_then(|t| t["tab_id"].as_str()).map(String::from))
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

fn close_docks(tab: &str) -> Result<()> {
    let root = root().to_string_lossy().into_owned();
    let layout = tree(tab)?;
    for pane in walk(&layout["root"]) {
        if is_dock(pane, &root) {
            call("pane.close", json!({ "pane_id": pane["pane_id"] }))?;
        }
    }
    Ok(())
}

fn move_pane(pane: &str, to: Value) -> Result<()> {
    let moved = call("pane.move", json!({ "pane_id": pane, "focus": false, "destination": to }))?;
    (moved["move_result"]["changed"] == true).then_some(()).ok_or_else(|| format!("pane.move: {pane} stayed where it was"))
}

/// Opens a dock under `target`, which keeps `ratio` of the height. A pane opens
/// at half its neighbor, and a tab full of programs redraws at that size; a
/// move takes a ratio, so the dock starts in a tab of its own behind this one.
fn dock_under(tab: &str, target: &str, ratio: f64) -> Result<()> {
    let opened = call(
        "plugin.pane.open",
        json!({ "plugin_id": "herdr-pacer", "entrypoint": "dock", "placement": "tab", "workspace_id": tab.split(':').next(), "focus": false }),
    )?;
    let dock = opened["plugin_pane"]["pane"]["pane_id"].as_str().unwrap_or_default();
    move_pane(dock, json!({ "type": "tab", "tab_id": tab, "target_pane_id": target, "split": "down", "ratio": ratio })).inspect_err(|_| {
        let _ = call("pane.close", json!({ "pane_id": dock })); // no dock left on its own
    })
}

fn open_dock(tab: &str) -> Result<()> {
    let layout = tree(tab)?;
    let (rects, _) = geometry(&layout["root"])?;
    let under = bottom(&layout["root"], &rects, 3 * rows() as i64);
    let mut panes: Vec<&str> = walk(under).into_iter().filter_map(|p| p["pane_id"].as_str()).collect();
    if panes.is_empty() || panes.len() > 1 && in_view()?.as_deref() != Some(tab) {
        return Ok(());
    }
    // before anyone steps out: it holds the tab open should the first pane close
    let first = panes.remove(0);
    dock_under(tab, first, dock_ratio(rows(), height(under, &rects)))?;
    let focused = panes.iter().copied().find(|p| layout["focused_pane_id"] == *p);
    panes.sort_by_key(|p| Some(*p) == focused); // last out, so the least typing goes astray
    for pane in &panes {
        let _ = move_pane(pane, json!({ "type": "new_tab" }));
    }
    let mut home = vec![first];
    for (pane, target, split, ratio) in rebuild(under) {
        // beside one that closed or did not make it back, anywhere in the tab will do
        let place = json!({ "type": "tab", "tab_id": tab, "target_pane_id": target, "split": split, "ratio": ratio });
        let anywhere = json!({ "type": "tab", "tab_id": tab, "split": split });
        let back = if home.contains(&target) { move_pane(pane, place) } else { Err(String::new()) };
        let _ = back.or_else(|_| move_pane(pane, anywhere));
        home.push(pane);
    }
    let Some(focused) = focused else { return Ok(()) };
    // a focus brings its tab into view, and the user may have gone on meanwhile
    let view = in_view()?.filter(|v| v != tab);
    call("pane.focus", json!({ "pane_id": focused }))?;
    view.map_or(Ok(()), |v| call("tab.focus", json!({ "tab_id": v })).map(drop))
}

/// Where a dock sits as the last of the rows of a layout: the split that sizes
/// it, that split's height and the dock's.
fn slot(layout: &Value, rects: &HashMap<String, Rect>) -> Option<(Vec<bool>, i64, i64)> {
    let own_root = root().to_string_lossy().into_owned();
    let (mut node, mut path) = (&layout["root"], vec![]);
    while is_split(node, "down") {
        if is_dock(&node["second"], &own_root) {
            return Some((path, height(node, rects), height(&node["second"], rects)));
        }
        node = &node["second"];
        path.push(true); // the second half
    }
    None
}

/// Gives the dock its height.
fn size(tab: &str) -> Result<()> {
    let layout = tree(tab)?;
    let (rects, _) = geometry(&layout["root"])?;
    let Some((path, whole, _)) = slot(&layout, &rects) else { return Ok(()) };
    call("layout.set_split_ratio", json!({ "tab_id": tab, "path": path, "ratio": dock_ratio(rows(), whole) })).map(drop)
}

/// What a dock finds when it looks at its tab.
#[derive(PartialEq)]
pub enum Seen {
    /// Docks are being placed: look again.
    Busy,
    Settled,
    /// Every other pane has closed, or it never got to its tab: it goes, and
    /// the tab with it, as a tab does without a dock.
    Alone,
}

/// A dock's own watch over its height and its company. Splits are shares, so it
/// would grow and shrink with whatever is around it, and one put in as Herdr
/// starts is measured before any terminal is there.
#[derive(Default)]
pub struct Fit {
    /// The tab's size and the height of the split the dock is in, last time.
    around: Option<(i64, i64, i64)>,
    dragged: bool,
}

impl Fit {
    /// Whether to set the height, from what is around the dock now and whether
    /// it has the height it should. Another height with nothing changed around
    /// it was dragged by hand, and stays.
    fn judge(&mut self, around: (i64, i64, i64), fits: bool) -> bool {
        if self.around.replace(around) == Some(around) {
            self.dragged = !fits;
        }
        !fits && !self.dragged
    }

    /// At the start, and after a resize.
    pub fn settle(&mut self) -> Seen {
        let Some(_lock) = none_placed() else { return Seen::Busy };
        let looked = || -> Result<_> {
            let mine = my_layout()?;
            let tab = mine["tab_id"].as_str().unwrap_or_default().to_string();
            let layout = tree(&tab)?;
            let (rects, area) = geometry(&layout["root"])?;
            Ok((rects.len() == 1, slot(&layout, &rects).map(|(_, whole, dock)| (tab, (area.w, area.h, whole), dock))))
        };
        match looked() {
            Ok((true, _)) => return Seen::Alone,
            Ok((_, Some((tab, around, dock)))) => {
                let should = around.2 as f64 * (1.0 - dock_ratio(rows(), around.2));
                if self.judge(around, (should - dock as f64).abs() < 1.0) {
                    let _ = size(&tab);
                }
            }
            _ => {}
        }
        Seen::Settled
    }
}

/// Whether this dock is all its tab has left. A tab behind another is not laid
/// out, so no resize tells.
pub fn alone() -> bool {
    let Some(_lock) = none_placed() else { return false };
    my_layout().is_ok_and(|l| l["panes"].as_array().is_some_and(|p| p.len() == 1))
}

fn my_layout() -> Result<Value> {
    let me = std::env::var("HERDR_PANE_ID").map_err(|e| e.to_string())?;
    Ok(call("pane.layout", json!({ "pane_id": me }))?["layout"].take())
}

/// Holds off the placing of docks, not the other docks looking after theirs.
fn none_placed() -> Option<std::fs::File> {
    let file = std::fs::File::create(crate::usage::state_dir().join("dock.lock")).ok()?;
    file.try_lock_shared().ok()?;
    Some(file)
}

/// Takes out a dock that a tab's first event put in before the tab was known
/// as a subagents tab; after the dock hooks, which wait their turn.
pub fn keep_out(tab: &str) -> Result<()> {
    let _lock = crate::usage::lock("dock.lock", true);
    close_docks(tab)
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
/// left alone, so a size dragged by hand stays and nothing redraws; unless it
/// is a restored shell or `fresh` ones are wanted: then a new one takes its
/// place, and no other pane moves.
fn ensure(tab: &str, fresh: bool) -> Result<()> {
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
    let found: Vec<&&Value> = panes.iter().filter(|p| is_dock(p, &root)).collect();
    if found.is_empty() {
        return open_dock(tab);
    }
    if panes.len() == 1 && !fresh && panes[0]["command"].is_array() {
        return Ok(()); // alone, a dock of this build closes by itself
    }
    let close = |p: &Value| call("pane.close", json!({ "pane_id": p["pane_id"] })).map(drop);
    if panes.len() == 1 {
        return close(found[0]);
    }
    let (rects, area) = geometry(&layout["root"])?;
    let wide = |p: &&&&Value| p["pane_id"].as_str().and_then(|id| rects.get(id)).is_some_and(|r| r.w >= area.w);
    let live = |p: &&&&Value| p["command"].is_array();
    let there = found.iter().filter(wide).find(live).or(found.iter().find(wide)).map(|p| **p);
    for extra in found.iter().filter(|p| there.is_none_or(|t| t["pane_id"] != p["pane_id"])) {
        close(extra)?; // duplicates
    }
    match there {
        None => open_dock(tab),
        Some(dock) if !fresh && dock["command"].is_array() => Ok(()),
        Some(old) => dock_under(tab, old["pane_id"].as_str().unwrap_or_default(), 0.5).and_then(|_| close(old)),
    }
}

/// Docks every tab that can take one from here, the one in view first. A tab
/// opened meanwhile found the lock taken, so the list is read again; so did one
/// that was visited, so the tab in view is looked at once more.
fn ensure_all(fresh: bool) -> Result<()> {
    let mut seen: Vec<String> = vec![];
    loop {
        let mut next = tabs()?;
        next.retain(|t| !seen.iter().any(|s| t["tab_id"] == s.as_str()));
        if next.is_empty() {
            return in_view()?.map_or(Ok(()), |tab| ensure(&tab, false));
        }
        next.sort_by_key(|t| t["focused"] != true);
        for id in next.iter().filter_map(|t| t["tab_id"].as_str()) {
            let _ = ensure(id, fresh); // one tab that will not take it leaves the others theirs
            seen.push(id.into());
            // each dock sets off hooks, and Herdr drops those past 32 at a time
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
}

/// Hides the dock in every tab, or brings it back.
pub fn toggle() -> Result<()> {
    let _lock = crate::usage::lock("dock.lock", true);
    let hide = !hidden();
    settings::save(&settings::Settings { hidden: hide, ..settings::load() }).inspect_err(|e| toast("herdr-pacer settings not saved", e))?;
    if !hide {
        return ensure_all(false);
    }
    // the tab we run from goes last: its dock may be the caller (the ✕ button),
    // and closing that pane ends this process
    let here = std::env::var("HERDR_TAB_ID").ok();
    let mut all = tabs()?;
    all.sort_by_key(|t| t["tab_id"].as_str() == here.as_deref());
    for tab in all {
        close_docks(tab["tab_id"].as_str().unwrap_or_default())?;
    }
    Ok(())
}

/// Puts a new dock in place of each, so an upgrade replaces those still running
/// an older build. False when the dock is hidden.
pub fn restart() -> Result<bool> {
    let _lock = crate::usage::lock("dock.lock", true);
    if !hidden() {
        return ensure_all(true).map(|_| true);
    }
    for tab in tabs()? {
        close_docks(tab["tab_id"].as_str().unwrap_or_default())?;
    }
    Ok(false)
}

/// The tab and workspace hooks, and startup, when a restored session's docks
/// are shells, all replaced at once. A lock still busy after a moment is held by
/// a copy docking many tabs, which looks at the tab in view before it leaves.
pub fn ensure_event() -> Result<()> {
    let moment = std::time::Duration::from_millis(20);
    let lock = (0..10).find_map(|_| crate::usage::lock("dock.lock", false).or_else(|| {
        std::thread::sleep(moment);
        None
    }));
    let Some(_lock) = lock else { return Ok(()) };
    if hidden() {
        return Ok(());
    }
    let Some(mut tab) = event_tab().filter(|_| std::env::var("HERDR_PLUGIN_EVENT").as_deref() != Ok("startup")) else {
        return ensure_all(false);
    };
    loop {
        let done = ensure(&tab, false);
        match in_view()? {
            Some(view) if view != tab => tab = view, // whatever came of the last one
            _ => return done,
        }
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
        let moves: Vec<_> = rebuild(&below).into_iter().map(|(p, to, d, r)| format!("{p} {} {to} {r}", d.as_str().unwrap())).collect();
        assert_eq!(moves, ["b right a 0.3", "c down b 0.6", "d right c 0.5"]);
        let rects: HashMap<_, _> = [("e", 0, 8), ("a", 8, 32), ("b", 8, 19), ("c", 27, 13), ("d", 27, 13)].map(|(id, y, h)| (id.to_string(), Rect { y, h, w: 50 })).into();
        assert_eq!(height(&below, &rects), 32);
        assert_eq!(bottom(&whole, &rects, 15), &below, "the row above stays out of it");
        assert_eq!(bottom(&whole, &rects, 33), &whole, "unless the last one is too low");
        assert!((dock_ratio(5.0, 40) - 0.875).abs() < 1e-9 && (dock_ratio(5.0, 80) - 0.9).abs() < 1e-9);
    }

    #[test]
    fn a_height_is_set_again_unless_it_was_dragged() {
        let mut fit = Fit::default();
        assert!(fit.judge((100, 40, 40), false), "wrong from the start: an upgrade, a restart");
        assert!(!fit.judge((100, 40, 40), true));
        assert!(fit.judge((100, 60, 60), false), "the terminal grew");
        assert!(!fit.judge((100, 60, 60), true));
        assert!(fit.judge((100, 60, 30), false), "a row above closed or was dragged");
        assert!(!fit.judge((100, 60, 30), true));
        assert!(!fit.judge((100, 60, 30), false), "only the dock changed: by hand");
        assert!(!fit.judge((100, 40, 20), false), "and stays so in another terminal");
        assert!(!fit.judge((100, 40, 20), true), "until it is dragged back");
        assert!(fit.judge((100, 60, 30), false));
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
