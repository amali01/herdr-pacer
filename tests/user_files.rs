//! The files setup and the hooks write back, through the real binary.

mod common;

use common::Sandbox;
use serde_json::json;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::Arc;
use toml_edit::DocumentMut;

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
