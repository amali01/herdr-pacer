//! The files setup and the hooks write back, through the real binary, in a
//! sandbox: a home, config and state of its own, and no Herdr but a fake one.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use toml_edit::DocumentMut;

struct Sandbox(PathBuf);

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let dir = std::env::temp_dir().join(format!("herdr-pacer-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["cfg", "state"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        Sandbox(dir)
    }

    fn path(&self, file: &str) -> PathBuf {
        self.0.join(file)
    }

    /// A Herdr that gives each request the answer of `answer`; what it was asked.
    fn herdr(&self, answer: impl Fn(&Value) -> Value + Send + 'static) -> Arc<Mutex<Vec<Value>>> {
        let listener = std::os::unix::net::UnixListener::bind(self.path("sock")).unwrap();
        let asked = Arc::new(Mutex::new(vec![]));
        let log = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                let _ = BufReader::new(&stream).read_line(&mut line);
                let request: Value = serde_json::from_str(&line).unwrap_or_default();
                let reply = answer(&request);
                log.lock().unwrap().push(request);
                let _ = writeln!(&stream, "{reply}");
            }
        });
        asked
    }

    /// Whether the command succeeded, and what it said.
    fn run(&self, args: &[&str]) -> (bool, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_herdr-pacer"))
            .args(args)
            .env_clear()
            .env("HOME", &self.0)
            .env("HERDR_CONFIG_PATH", self.path("config.toml"))
            .env("HERDR_PLUGIN_CONFIG_DIR", self.path("cfg"))
            .env("HERDR_PACER_STATE_DIR", self.path("state"))
            .env("HERDR_SOCKET_PATH", self.path("sock"))
            .env("HERDR_TAB_ID", "w1:t1")
            .output()
            .unwrap();
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn commands(doc: &DocumentMut) -> Vec<String> {
    let list = &doc["keys"]["command"];
    let inline = list.as_array().into_iter().flatten().filter_map(|v| v.as_inline_table()?.get("command")?.as_str());
    let tables = list.as_array_of_tables().into_iter().flatten().filter_map(|t| t.get("command")?.as_str());
    inline.chain(tables).map(String::from).collect()
}

#[test]
fn setup_keeps_a_config_valid_however_it_is_laid_out() {
    let ours = ["herdr-pacer.dock-toggle", "herdr-pacer.subagents-toggle"];
    let htop = r#"{ key = "alt+x", type = "shell", command = "htop" }"#;
    let layouts = [
        ("a blank line above", format!("[keys]\nnew_tab = \"x\"\n\ncommand = [{htop}]\n")),
        ("comments all over", format!("# top\nui = {{ sidebar_width = 30 }} # wide\n\n# my keys\n[keys]\n# mine\ncommand = [\n  # first\n  {htop}, # htop\n  # last\n]\n")),
        ("sidebar inline", "[ui]\nmouse = true\n\nsidebar = { collapsed = true }\n\n[[keys.command]]\nkey = \"alt+x\"\ncommand = \"htop\"\n".into()),
        ("dotted", format!("ui.sidebar = {{ collapsed = true }}\n\nkeys.command = [{htop}]\n")),
        ("keys inline", format!("\n# all\nkeys = {{ new_tab = \"x\", command = [{htop}] }}\n")),
        ("windows line ends", format!("# top\r\n\r\nui = {{ sidebar_width = 30 }}\r\n[keys]\r\n\r\ncommand = [{htop}]\r\n")),
        ("an empty list", "[keys]\ncommand = []\n".into()),
        ("nothing", String::new()),
    ];
    for (name, before) in layouts {
        let sandbox = Sandbox::new("layout");
        let config = sandbox.path("config.toml");
        std::fs::write(&config, &before).unwrap();
        let (ok, said) = sandbox.run(&["setup"]);
        assert!(ok, "{name}: {said}");
        let after = std::fs::read_to_string(&config).unwrap();
        let doc: DocumentMut = after.parse().unwrap_or_else(|e| panic!("{name}: {e}\n{after}"));
        let had: DocumentMut = before.parse().unwrap();
        let mut want = if before.contains("htop") { commands(&had) } else { vec![] };
        want.extend(ours.map(String::from));
        assert_eq!(commands(&doc), want, "{name}\n{after}");
        assert!(doc["ui"]["sidebar"]["agents"]["rows"].as_array().is_some(), "{name}\n{after}");
        for comment in before.split('#').skip(1).filter_map(|c| c.lines().next()) {
            assert!(after.contains(&format!("#{comment}")), "{name}: lost the comment `{comment}`\n{after}");
        }
        assert!(sandbox.run(&["setup"]).0);
        assert_eq!(std::fs::read_to_string(&config).unwrap(), after, "{name}: a second setup changes nothing");
    }
}

#[test]
fn the_users_own_tab_bar_entries_stay_in_either_form() {
    for entries in ["[[ui.tab_bar_right]]\ntype = \"zoom\"\n\n[[ui.tab_bar_right]]\ntype = \"datetime\"\n", "[ui]\ntab_bar_right = [{ type = \"zoom\" }, { type = \"datetime\" }]\n"] {
        let sandbox = Sandbox::new("tabbar");
        let config = sandbox.path("config.toml");
        std::fs::write(&config, entries).unwrap();
        for (on, ours) in [(true, 3), (false, 0)] {
            std::fs::write(sandbox.path("cfg/settings.json"), format!(r#"{{"tabbar": {{"agents": {{"claude": {on}}}}}}}"#)).unwrap();
            assert!(sandbox.run(&["setup"]).0);
            let after = std::fs::read_to_string(&config).unwrap();
            assert!(after.parse::<DocumentMut>().is_ok() && after.contains("zoom") && after.contains("datetime"), "{after}");
            assert_eq!(after.matches(" tabbar ").count(), ours, "{after}");
        }
    }
}

#[test]
fn a_file_that_cannot_be_read_is_left_as_it_is() {
    let sandbox = Sandbox::new("unreadable");
    let intact = |file: &str, bytes: &[u8], args: &[&str]| {
        std::fs::create_dir_all(sandbox.path(file).parent().unwrap()).unwrap();
        std::fs::write(sandbox.path(file), bytes).unwrap();
        let (ok, said) = sandbox.run(args);
        assert!(!ok && said.contains(Path::new(file).file_name().unwrap().to_str().unwrap()), "{file}: {said}");
        assert_eq!(std::fs::read(sandbox.path(file)).unwrap(), bytes, "{file}");
        std::fs::remove_file(sandbox.path(file)).unwrap();
    };
    intact("config.toml", b"# caf\xe9\n[theme]\nname = \"nord\"\n", &["setup"]);
    intact("config.toml", b"ui = 5\n", &["setup"]);
    intact("cfg/settings.json", br#"{"levels": {"at": [10, 20, 30]},}"#, &["toggle"]);
    intact("cfg/settings.json", b"{\"claude\": \"caf\xe9\"}", &["toggle"]);
    for odd in ["[]", r#"{"hooks": "x"}"#, r#"{"hooks": []}"#, r#"{"hooks": {"SubagentStart": {"a": 1}}}"#] {
        intact(".claude/settings.json", odd.as_bytes(), &["claude-hook", "install"]);
    }
}

#[test]
fn a_subagents_tab_is_forgotten_only_when_herdr_says_it_is_gone() {
    let sandbox = Sandbox::new("tabs");
    let file = sandbox.path("state/subagents-tab-w1");
    std::fs::write(&file, "w1:t2").unwrap();
    std::fs::File::options().append(true).open(&file).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(600)).unwrap();
    // a Herdr that lists nothing, as one starting up might: first it still knows the tab, then it does not
    let gone = Arc::new(AtomicBool::new(false));
    let says_gone = gone.clone();
    sandbox.herdr(move |request| match request["method"] == "tab.get" && says_gone.load(SeqCst) {
        true => json!({ "error": { "message": "tab w1:t2 not found" } }),
        false => json!({ "result": {} }),
    });
    assert!(sandbox.run(&["tree", "sync"]).0);
    assert!(file.exists(), "an empty list is no proof");
    gone.store(true, SeqCst);
    assert!(sandbox.run(&["tree", "sync"]).0);
    assert!(!file.exists());
}

#[test]
fn a_dock_comes_in_at_its_height_and_never_stays_behind_alone() {
    for tab_still_there in [true, false] {
        let sandbox = Sandbox::new("dock");
        let docked = AtomicBool::new(false);
        let asked = sandbox.herdr(move |request| {
            let pane = |id: &str, y: i64, h: i64| json!({ "pane_id": id, "rect": { "x": 0, "y": y, "width": 100, "height": h } });
            let result = match request["method"].as_str().unwrap_or_default() {
                "layout.export" => json!({ "layout": { "focused_pane_id": "w1:p1", "root": { "type": "pane", "pane_id": "w1:p1" } } }),
                "pane.layout" => json!({ "layout": {
                    "area": { "x": 0, "y": 0, "width": 100, "height": 40 },
                    "panes": if docked.load(SeqCst) { json!([pane("w1:p1", 0, 35), pane("w1:p2", 35, 5)]) } else { json!([pane("w1:p1", 0, 40)]) } } }),
                "plugin.pane.open" => json!({ "plugin_pane": { "pane": { "pane_id": "w1:p2" } } }),
                "pane.move" if tab_still_there => {
                    docked.store(true, SeqCst);
                    json!({ "move_result": { "changed": true } })
                }
                "pane.move" => return json!({ "error": { "message": "tab w1:t1 not found" } }),
                _ => json!({}),
            };
            json!({ "result": result })
        });
        assert_eq!(sandbox.run(&["ensure"]).0, tab_still_there);
        let asked = asked.lock().unwrap();
        let of = |method: &str| asked.iter().filter(|r| r["method"] == method).map(|r| r["params"].clone()).collect::<Vec<_>>();
        let opened = of("plugin.pane.open");
        // "split" would open it at half the tab, for every program there to redraw at
        assert_eq!((opened.len(), &opened[0]["placement"], &opened[0]["workspace_id"]), (1, &json!("tab"), &json!("w1")));
        let to = &of("pane.move")[0]["destination"];
        assert_eq!((&to["target_pane_id"], &to["split"], &to["ratio"]), (&json!("w1:p1"), &json!("down"), &json!(0.875)));
        assert_eq!(of("pane.close"), if tab_still_there { vec![] } else { vec![json!({ "pane_id": "w1:p2" })] });
    }
}
