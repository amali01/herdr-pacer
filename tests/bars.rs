//! What is sent to Herdr for the sidebar's bars, through the real binary.

mod common;

use common::Sandbox;
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex};

/// A Herdr with two Claude agents that keeps the tokens it is given.
fn herdr(sandbox: &Sandbox) -> (Arc<Mutex<Map<String, Value>>>, impl Fn() -> usize) {
    let tokens = Arc::new(Mutex::new(Map::new()));
    let kept = tokens.clone();
    let asked = sandbox.herdr(move |request| {
        let (mut kept, p) = (kept.lock().unwrap(), &request["params"]);
        let of = |kept: &Map<String, Value>, id: &str| json!({ "pane_id": id, "agent": "claude", "tokens": kept.get(id).cloned().unwrap_or(json!({})) });
        json!({ "result": match request["method"].as_str().unwrap() {
            "agent.list" => json!({ "agents": [of(&kept, "w1:p1"), of(&kept, "w1:p2")] }),
            "pane.get" => json!({ "pane": of(&kept, p["pane_id"].as_str().unwrap()) }),
            "pane.report_metadata" => {
                let pane = kept.entry(p["pane_id"].as_str().unwrap()).or_insert(json!({})).as_object_mut().unwrap();
                pane.extend(p["tokens"].as_object().unwrap().clone());
                pane.retain(|_, v| !v.is_null());
                json!({})
            }
            _ => json!({}),
        } })
    });
    (tokens, move || asked.lock().unwrap().drain(..).filter(|r| r["method"] == "pane.report_metadata").count())
}

#[test]
fn only_bars_that_changed_are_sent_and_all_of_them_now_and_then() {
    let sandbox = Sandbox::new("bars");
    let (tokens, sent) = herdr(&sandbox);
    let line = |pct: u32| {
        let payload = json!({ "context_window": { "used_percentage": pct } }).to_string();
        assert!(sandbox.run_fed(&["statusline"], &[("HERDR_PANE_ID", "w1:p1")], &payload).0);
    };
    let fetch = || assert!(sandbox.run(&["fetch"]).0);
    line(42);
    assert_eq!((sent(), tokens.lock().unwrap()["w1:p1"]["pacer_ctx_ok"].as_str().unwrap().contains("42%")), (1, true));
    fetch();
    assert!(sent() > 0, "the first time, all");
    fetch();
    assert_eq!(sent(), 0, "nothing changed");
    line(95);
    assert_eq!((sent(), tokens.lock().unwrap()["w1:p1"].get("pacer_ctx_ok")), (1, None));
    std::fs::write(sandbox.path("cfg/settings.json"), r#"{"sidebar": {"style": "numbers"}}"#).unwrap();
    fetch();
    assert_eq!(sent(), 1, "the pane that shows a bar");
    let renewed = std::fs::File::options().append(true).open(sandbox.path("state/bars-renewed")).unwrap();
    renewed.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(4000)).unwrap();
    fetch();
    assert_eq!(sent(), 2, "all of them before they expire");
}

/// A stand-in for the codex CLI: notes each start, and answers with 48% used,
/// or as one that does not know the setting we start it with.
fn codex(sandbox: &Sandbox, knows_the_setting: bool) -> String {
    let file = sandbox.path("codex");
    let refuse = if knows_the_setting { "" } else { "case \"$*\" in *features.plugins*) exit 1;; esac" };
    let answer = json!({ "id": 3, "result": { "rateLimits": { "primary": { "usedPercent": 48, "windowDurationMins": 300 } } } });
    let script = format!("#!/bin/sh\necho start >> '{}'\n{refuse}\necho '{answer}'\nread line\n", sandbox.path("starts").display());
    std::fs::write(&file, script).unwrap();
    std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    file.to_str().unwrap().into()
}

#[test]
fn codex_is_started_when_it_was_used_or_asked_for_not_every_minute() {
    for (name, knows, once) in [("codex-new", true, 1), ("codex-old", false, 2)] {
        let sandbox = Sandbox::new(name);
        let bin = codex(&sandbox, knows);
        let env = [("HERDR_PACER_CODEX_BIN", bin.as_str()), ("HERDR_PLUGIN_EVENT_JSON", r#"{"pane_id":"w1:p1"}"#), ("HERDR_PACER_EVENT_SETTLE", "0")];
        let starts = || std::fs::read_to_string(sandbox.path("starts")).unwrap_or_default().lines().count();
        let minute_later = || {
            let cache = std::fs::File::options().append(true).open(sandbox.path("state/usage.json")).unwrap();
            cache.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(70)).unwrap();
        };
        let shown = || std::fs::read_to_string(sandbox.path("state/usage.json")).unwrap().contains(r#""pct":48"#);
        sandbox.run_with(&["fetch", "due"], &env);
        assert!(shown() && starts() == once, "{name}: {} starts", starts());
        minute_later();
        sandbox.run_with(&["fetch", "due"], &env);
        assert!(shown() && starts() == once, "{name}: the reading holds");
        sandbox.run_with(&["fetch"], &env);
        assert_eq!(starts(), 2 * once, "{name}: asked for");
        // a codex agent ends a turn
        sandbox.herdr(|request| match request["method"].as_str().unwrap() {
            "pane.get" => json!({ "result": { "pane": { "agent": "codex" } } }),
            _ => json!({ "result": {} }),
        });
        minute_later();
        sandbox.run_with(&["panes", "event"], &env);
        assert_eq!(starts(), 3 * once, "{name}: it was used");
    }
}
