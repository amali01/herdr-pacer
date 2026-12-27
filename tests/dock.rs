//! Where the dock goes, through the real binary and a Herdr that keeps tabs,
//! splits and focus the way the real one does.

mod common;

use common::Sandbox;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const AREA: (i64, i64) = (100, 40);

struct Herdr {
    /// (tab, its splits, its focused pane)
    tabs: Vec<(String, Value, String)>,
    view: String,
    zoomed: String,
    opened: usize,
    /// refuses to move this pane into a tab, once
    stuck: String,
    /// where the user goes as soon as a pane steps out
    wanders: Option<String>,
    stepped_out: Vec<String>,
}

fn pane(id: &str) -> Value {
    json!({ "type": "pane", "pane_id": id })
}

fn split(direction: &str, ratio: f64, first: Value, second: Value) -> Value {
    json!({ "type": "split", "direction": direction, "ratio": ratio, "first": first, "second": second })
}

fn dock(id: &str) -> Value {
    json!({ "type": "pane", "pane_id": id, "label": "usage", "command": ["sh", "-c", "exec \"/p/herdr-pacer\" dock"] })
}

/// `node` with the pane `id` made into what `f` gives, None to take it out.
fn change(node: &Value, id: &str, f: &dyn Fn(&Value) -> Option<Value>) -> Option<Value> {
    if node["type"] == "pane" {
        return if node["pane_id"] == id { f(node) } else { Some(node.clone()) };
    }
    match (change(&node["first"], id, f), change(&node["second"], id, f)) {
        (Some(a), Some(b)) => Some(split(node["direction"].as_str().unwrap(), node["ratio"].as_f64().unwrap(), a, b)),
        (a, b) => a.or(b),
    }
}

/// Every pane with its x, y, width and height.
fn places(node: &Value, (x, y, w, h): (i64, i64, i64, i64)) -> Vec<(Value, (i64, i64, i64, i64))> {
    if node["type"] == "pane" {
        return vec![(node.clone(), (x, y, w, h))];
    }
    let part = |all: i64| (all as f64 * node["ratio"].as_f64().unwrap()).round() as i64;
    let (a, b) = match node["direction"] == "right" {
        true => ((x, y, part(w), h), (x + part(w), y, w - part(w), h)),
        false => ((x, y, w, part(h)), (x, y + part(h), w, h - part(h))),
    };
    [places(&node["first"], a), places(&node["second"], b)].concat()
}

impl Herdr {
    fn tab_of(&self, pane: &str) -> Option<usize> {
        self.tabs.iter().position(|t| self.panes(&t.1).iter().any(|p| p["pane_id"] == pane))
    }

    fn panes(&self, root: &Value) -> Vec<Value> {
        places(root, (0, 0, AREA.0, AREA.1)).into_iter().map(|p| p.0).collect()
    }

    fn take(&mut self, id: &str) -> Option<Value> {
        let at = self.tab_of(id)?;
        let taken = self.panes(&self.tabs[at].1).into_iter().find(|p| p["pane_id"] == id);
        match change(&self.tabs[at].1, id, &|_| None) {
            None => drop(self.tabs.remove(at)),
            Some(rest) => {
                if self.tabs[at].2 == id {
                    self.tabs[at].2 = self.panes(&rest)[0]["pane_id"].as_str().unwrap().into();
                }
                self.tabs[at].1 = rest;
            }
        }
        taken
    }

    fn new_tab(&mut self, pane: Value) {
        self.opened += 1;
        let id = pane["pane_id"].as_str().unwrap().to_string();
        self.tabs.push((format!("w1:new{}", self.opened), pane, id));
    }

    fn answer(&mut self, method: &str, p: &Value) -> Option<Value> {
        let text = |k: &str| p[k].as_str().unwrap_or_default().to_string();
        let tab = self.tabs.iter().position(|t| t.0 == text("tab_id"));
        Some(match method {
            "tab.list" => json!({ "tabs": self.tabs.iter().map(|t| json!({ "tab_id": t.0, "focused": t.0 == self.view })).collect::<Vec<_>>() }),
            "tab.focus" => {
                self.view = self.tabs[tab?].0.clone();
                json!({})
            }
            "pane.focus" => {
                let at = self.tab_of(&text("pane_id"))?;
                self.tabs[at].2 = text("pane_id");
                self.view = self.tabs[at].0.clone(); // as Herdr does
                json!({})
            }
            "layout.export" => {
                let (id, root, focused) = &self.tabs[tab?];
                json!({ "layout": { "root": root, "focused_pane_id": focused, "zoomed": *id == self.zoomed } })
            }
            "pane.layout" => {
                let at = self.tab_of(&text("pane_id"))?;
                let panes: Vec<_> = places(&self.tabs[at].1, (0, 0, AREA.0, AREA.1))
                    .iter()
                    .map(|(p, (x, y, w, h))| json!({ "pane_id": p["pane_id"], "rect": { "x": x, "y": y, "width": w, "height": h } }))
                    .collect();
                json!({ "layout": { "area": { "width": AREA.0, "height": AREA.1 }, "panes": panes } })
            }
            "plugin.pane.open" => {
                assert_eq!(p["placement"], "tab", "a split would open it at half the tab");
                let id = format!("w1:dock{}", self.opened);
                self.new_tab(dock(&id));
                json!({ "plugin_pane": { "pane": { "pane_id": id } } })
            }
            "pane.close" => {
                self.take(&text("pane_id"))?;
                json!({})
            }
            "pane.move" => {
                let (id, to) = (text("pane_id"), &p["destination"]);
                if to["type"] == "tab" && id == self.stuck {
                    self.stuck.clear();
                    return None;
                }
                let into = self.tabs.iter().position(|t| to["tab_id"] == t.0.as_str());
                if to["type"] == "new_tab" {
                    let moved = self.take(&id)?;
                    self.new_tab(moved);
                    self.stepped_out.push(id);
                    self.view = self.wanders.take().unwrap_or(self.view.clone());
                } else {
                    let into = self.tabs[into?].0.clone();
                    let target = to["target_pane_id"].as_str().map(String::from).unwrap_or_else(|| self.tabs.iter().find(|t| t.0 == into).unwrap().2.clone());
                    if self.tab_of(&target).is_none_or(|t| self.tabs[t].0 != into) {
                        return None;
                    }
                    let moved = self.take(&id)?;
                    let at = self.tabs.iter().position(|t| t.0 == into)?;
                    let put = |here: &Value| Some(split(to["split"].as_str().unwrap(), to["ratio"].as_f64().unwrap_or(0.5), here.clone(), moved.clone()));
                    self.tabs[at].1 = change(&self.tabs[at].1, &target, &put)?;
                }
                json!({ "move_result": { "changed": true } })
            }
            "layout.set_split_ratio" => {
                let mut node = &mut self.tabs[tab?].1;
                for second in p["path"].as_array()? {
                    node = &mut node[if *second == true { "second" } else { "first" }];
                }
                node["ratio"] = p["ratio"].clone();
                json!({})
            }
            _ => json!({}),
        })
    }
}

struct Stage {
    sandbox: Sandbox,
    herdr: Arc<Mutex<Herdr>>,
}

impl Stage {
    /// Tabs of the given splits, each focused on the pane named.
    fn new(name: &str, tabs: &[(Value, &str)]) -> Stage {
        let sandbox = Sandbox::new(name);
        sandbox.run(&["migrate"]); // with no Herdr yet: the one-time step is asked about on its own
        let tabs: Vec<_> = tabs.iter().enumerate().map(|(i, (root, focused))| (format!("w1:t{i}"), root.clone(), focused.to_string())).collect();
        let herdr = Arc::new(Mutex::new(Herdr { view: tabs[0].0.clone(), tabs, zoomed: String::new(), opened: 0, stuck: String::new(), wanders: None, stepped_out: vec![] }));
        let plays = herdr.clone();
        sandbox.herdr(move |request| match plays.lock().unwrap().answer(request["method"].as_str().unwrap(), &request["params"]) {
            Some(result) => json!({ "result": result }),
            None => json!({ "error": { "message": "not found" } }),
        });
        Stage { sandbox, herdr }
    }

    fn hook(&self, event: &str, tab: &str) {
        let (ok, said) = self.sandbox.run_with(&["ensure"], &[("HERDR_PLUGIN_EVENT", event), ("HERDR_TAB_ID", tab)]);
        assert!(ok, "{said}");
    }

    fn visit(&self, tab: &str) {
        self.herdr.lock().unwrap().view = tab.into();
        self.hook("tab.focused", tab);
    }

    fn is_dock(p: &Value) -> bool {
        p["command"].is_array()
    }

    /// The docks of a tab: (id, width, height).
    fn docks(&self, tab: usize) -> Vec<(String, i64, i64)> {
        let h = self.herdr.lock().unwrap();
        let all = places(&h.tabs[tab].1, (0, 0, AREA.0, AREA.1));
        all.iter().filter(|p| Self::is_dock(&p.0)).map(|(p, (_, _, w, h))| (p["pane_id"].as_str().unwrap().into(), *w, *h)).collect()
    }

    /// A tab's splits and focus without its dock.
    fn users(&self, tab: usize) -> (Value, String) {
        let h = self.herdr.lock().unwrap();
        let (_, root, focused) = &h.tabs[tab];
        let own = h.panes(root).into_iter().filter(Self::is_dock).fold(root.clone(), |r, d| change(&r, d["pane_id"].as_str().unwrap(), &|_| None).unwrap());
        (own, focused.clone())
    }

    fn view(&self) -> String {
        self.herdr.lock().unwrap().view.clone()
    }

    fn tabs(&self) -> usize {
        self.herdr.lock().unwrap().tabs.len()
    }
}

fn is_a_dock(docks: &[(String, i64, i64)]) -> bool {
    matches!(docks, [(_, 100, 5)])
}

fn columns() -> Value {
    split("right", 0.3, pane("a"), split("down", 0.6, pane("b"), split("right", 0.5, pane("c"), pane("d"))))
}

fn pair() -> Value {
    split("right", 0.7, pane("left"), pane("right"))
}

#[test]
fn a_visited_tab_gets_its_dock_and_keeps_its_splits() {
    let layouts = [pane("a"), columns(), split("down", 0.3, pane("top"), columns()), split("down", 0.9, columns(), pane("low"))];
    for focused in ["a", "c", "d"] {
        let tabs: Vec<_> = layouts.iter().map(|l| (l.clone(), if l["type"] == "pane" { "a" } else { focused })).collect();
        for (i, tab) in tabs.iter().enumerate() {
            let stage = Stage::new(&format!("visit-{focused}-{i}"), std::slice::from_ref(tab));
            stage.visit("w1:t0");
            let docks = stage.docks(0);
            assert!(is_a_dock(&docks), "layout {i}: {docks:?}");
            assert_eq!(stage.users(0), (tab.0.clone(), tab.1.to_string()), "layout {i}");
            assert_eq!(stage.tabs(), 1, "nothing left in a tab of its own");
            stage.visit("w1:t0");
            assert_eq!(stage.docks(0), docks, "and is left alone after");
        }
    }
}

#[test]
fn behind_the_tab_in_view_no_pane_of_the_users_moves() {
    let stage = Stage::new("behind", &[(pane("v"), "v"), (pane("one"), "one"), (columns(), "c"), (split("down", 0.5, pair(), pane("z")), "z"), (pane("full"), "full")]);
    stage.herdr.lock().unwrap().zoomed = "w1:t4".into();
    let docked = || (0..5).map(|t| is_a_dock(&stage.docks(t))).collect::<Vec<_>>();
    stage.hook("startup", "w1:t0");
    assert_eq!(docked(), [true, true, false, true, false], "side by side, and zoomed, wait");
    assert_eq!((stage.view().as_str(), stage.users(2)), ("w1:t0", (columns(), "c".into())));
    stage.visit("w1:t2");
    assert_eq!((docked()[2], stage.view().as_str(), stage.users(2)), (true, "w1:t2", (columns(), "c".into())));
    // hidden everywhere, and shown again
    let toggle = || assert!(stage.sandbox.run(&["toggle"]).0);
    toggle();
    assert_eq!((docked(), stage.tabs()), (vec![false; 5], 5));
    stage.visit("w1:t1");
    assert!(stage.docks(1).is_empty(), "hidden stays hidden");
    toggle();
    assert_eq!(docked(), [true, true, false, true, false]);
    assert_eq!((stage.view().as_str(), stage.users(3)), ("w1:t1", (split("down", 0.5, pair(), pane("z")), "z".into())));
}

#[test]
fn an_upgrade_and_a_restart_swap_docks_in_place() {
    let shell = json!({ "type": "pane", "pane_id": "old", "label": "usage", "cwd": "/p" });
    for (name, old, fresh) in [("restored", shell, false), ("running", dock("old"), true)] {
        let stage = Stage::new(name, &[(pane("v"), "v"), (split("down", 0.875, columns(), old), "c")]);
        let env = [("HERDR_PLUGIN_EVENT", "startup"), ("HERDR_PLUGIN_ROOT", "/p")];
        assert!(stage.sandbox.run_with(&[if fresh { "migrate" } else { "ensure" }], &env).0);
        let docks = stage.docks(1);
        assert!(is_a_dock(&docks) && docks[0].0 != "old", "{name}: {docks:?}");
        assert_eq!((stage.users(1), stage.tabs(), stage.view().as_str()), ((columns(), "c".into()), 2, "w1:t0"), "{name}");
    }
}

#[test]
fn a_pane_that_will_not_go_back_to_its_place_is_still_in_its_tab() {
    let stage = Stage::new("stuck", &[(columns(), "a")]);
    stage.herdr.lock().unwrap().stuck = "b".into();
    stage.visit("w1:t0");
    let h = stage.herdr.lock().unwrap();
    assert_eq!((h.tabs.len(), h.panes(&h.tabs[0].1).len()), (1, 5), "four panes and the dock");
}

#[test]
fn the_view_stays_where_the_user_went_and_the_focused_pane_steps_out_last() {
    let stage = Stage::new("wanders", &[(columns(), "b"), (pane("one"), "one")]);
    stage.herdr.lock().unwrap().wanders = Some("w1:t1".into());
    stage.visit("w1:t0");
    assert_eq!((stage.view().as_str(), stage.users(0)), ("w1:t1", (columns(), "b".into())));
    assert_eq!(stage.herdr.lock().unwrap().stepped_out, ["c", "d", "b"]);
}

#[test]
fn one_dock_is_left_of_two_and_none_in_a_tab_of_its_own() {
    let twice = split("down", 0.75, split("down", 0.8, pane("a"), dock("extra")), dock("wide"));
    let stage = Stage::new("twice", &[(twice, "a"), (dock("older"), "older"), (pane("b"), "b")]);
    stage.visit("w1:t0");
    assert_eq!(stage.docks(0).len(), 1);
    assert!(stage.sandbox.run(&["migrate"]).0);
    assert_eq!(stage.tabs(), 2, "an older build's, left alone, does not close itself");
}

#[test]
fn a_hook_waits_a_moment_for_the_lock() {
    let stage = Stage::new("busy", &[(pane("a"), "a")]);
    let lock = std::fs::File::create(stage.sandbox.path("state/dock.lock")).unwrap();
    lock.lock().unwrap();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(60));
        drop(lock);
    });
    stage.visit("w1:t0");
    assert!(is_a_dock(&stage.docks(0)));
}

#[test]
fn a_hook_looks_at_the_tab_gone_on_to() {
    let stage = Stage::new("gone-on", &[(pane("one"), "one"), (columns(), "a")]);
    stage.herdr.lock().unwrap().view = "w1:t1".into(); // by the time the hook for the first one runs
    stage.hook("tab.focused", "w1:t0");
    assert!(is_a_dock(&stage.docks(0)) && is_a_dock(&stage.docks(1)));
}
