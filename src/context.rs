//! Bars under each agent row in the sidebar: its context window, and the 5h
//! and weekly windows of the account it runs on — whichever the settings pick,
//! one row each or all on one line.
//!
//! A bar rides on pane metadata tokens. Herdr's `rules` can only recolor a
//! token whose value parses as a number, and a bar is braille, so the color
//! travels in the token name: of pacer_<m>_{ok,warn,hot,crit} exactly one is
//! reported, carrying the label, the percentage and the used dots, and
//! config.toml colors each. All on one line, one token (pacer_use_<level>)
//! carries every number.
//!
//!   ctx 58% ⣤⣤⣤⣤⣤⣤⣀⣀⣀⣀        claude reports its own through `statusline`
//!   5h   5% ⣀⣀⣀⣀⣀⣀⣀⣀⣀⣀        codex from its composer footer, opencode from
//!   wk  48% ⣤⣤⣤⣤⣤⣀⣀⣀⣀⣀        its SQLite; 5h and weekly from the usage cache

use crate::herdr::{self, call};
use crate::settings::{self, Settings, METRICS};
use crate::usage;
use serde_json::{json, Map, Value};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

const BUCKETS: [&str; 4] = ["ok", "warn", "hot", "crit"];

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// The tokens of metric `m` (an index into METRICS) on a row of its own at
/// `pct`, or the ones that clear it (`None`). The rail rides in the used
/// token, in its color, since a separate one would sit behind " · ". The agent
/// tree's lines lead the row and fill some of its `width` cells; a bar that
/// would not fit is left out. The lines are the row's own token, set only
/// beside a number, so a row with none still hides.
fn tokens(m: usize, pct: Option<u32>, s: &Settings, lines: &str, width: usize) -> Map<String, Value> {
    let prefix = METRICS[m].1;
    let labeled = s.metrics.iter().filter(|&&on| on).count() > 1;
    let cells = if s.sidebar_style.is_none() { 0 } else { env_u64("HERDR_PACER_CTX_CELLS", 10) as usize };
    let head = |p: u32| if labeled { format!("{prefix:<3} {p:>3}%") } else { format!("{p:>3}%") };
    // lines with no line in them are only an indent: it rides in the value, no
    // dot left floating after nothing
    let (indent, lines) = match lines.contains('│') {
        true => (String::new(), lines),
        false => (lines.replace('⠀', " "), ""),
    };
    let cells = match pct {
        // the lines, Herdr's " · " after them, the number, a space, the bar
        Some(p) if !lines.is_empty() && lines.chars().count() + 3 + head(p).chars().count() + 1 + cells > width => 0,
        Some(p) if indent.chars().count() + head(p).chars().count() + 1 + cells > width => 0,
        _ => cells,
    };
    let text = |p: u32, used: &str| {
        let row = if cells == 0 { head(p) } else { format!("{} {used}", head(p)) };
        crate::tree::lead(format!("{indent}{row}"))
    };
    let mut map = Map::new();
    let bar = pct
        .map(|p| usage::bar(p, cells, s.sidebar_style.unwrap_or(usage::Style::Dots), s.sidebar_size))
        .map(|(used, rail)| used + &rail);
    for b in BUCKETS {
        let mine = pct.is_some_and(|p| usage::bucket(p, &s.levels) == b);
        let value = match (&bar, mine) {
            (Some(used), true) => json!(text(pct.unwrap_or(0), used)),
            _ => Value::Null,
        };
        map.insert(format!("pacer_{prefix}_{b}"), value);
    }
    let lines = (pct.is_some() && !lines.is_empty()).then(|| lines.to_string());
    map.insert(format!("pacer_lines_{prefix}"), lines.map_or(Value::Null, Value::from));
    map
}

// ── the rows config.toml carries ──

/// A metric's row: the tree's lines in their own gray token, then a token per
/// level.
fn group(prefix: &str, colors: &[String; 4]) -> String {
    let used: Vec<String> = BUCKETS
        .iter()
        .zip(colors)
        .map(|(b, fg)| format!("{{ token = \"$pacer_{prefix}_{b}\", fg = \"{fg}\" }}"))
        .collect();
    format!("[\"$pacer_lines_{prefix}\", {}]", used.join(", "))
}

/// Every metric on one line under an agent, for the one-line layout: one token, which has one color, so the line takes its fullest
/// window's, none while all are fine. Labels in superscript, so it fits
/// after the tree's lines.
fn line_tokens(lines: &str, pcts: [Option<u32>; 3], s: &Settings) -> Map<String, Value> {
    let parts: Vec<String> = METRICS.iter().zip(pcts).filter_map(|(m, p)| Some(format!("{}{}", crate::tree::tiny(m.1), p?))).collect();
    let worst = pcts.iter().flatten().max().map(|&p| usage::bucket(p, &s.levels)).filter(|_| !parts.is_empty());
    // as on the bar rows: lines with no line in them are only an indent
    let (text, lines) = match lines.contains('│') {
        true => (parts.join(" "), lines),
        false => (crate::tree::lead(format!("{}{}", lines.replace('⠀', " "), parts.join(" "))), ""),
    };
    let mut map: Map<String, Value> =
        BUCKETS.iter().map(|b| (format!("pacer_use_{b}"), if worst == Some(*b) { json!(text) } else { Value::Null })).collect();
    let lines = (worst.is_some() && !lines.is_empty()).then(|| lines.to_string());
    map.insert("pacer_lines_use".into(), lines.map_or(Value::Null, Value::from));
    map
}

/// `[ui.sidebar.agents] rows` for the chosen layout. Rows of metrics that are
/// switched off stay: Herdr hides a row whose tokens are all unreported.
pub fn rows_toml(s: &Settings, palette: &crate::theme::Palette) -> String {
    // the agent tree: its branch, Herdr's own circle, the name as Herdr draws
    // one, then its repo and account in Herdr's gray
    let fg = |c: &Option<String>| c.as_ref().map(|c| format!(", fg = \"{c}\"")).unwrap_or_default();
    let mut rows = vec![format!(
        "[\"$pacer_branch\", \"state_icon\", {{ token = \"$pacer_name\"{}, bold = true }}, \"$pacer_repo\"]",
        fg(&palette.subtext0)
    )];
    match s.one_line {
        true => rows.push(format!(
            "[\"$pacer_lines_use\", \"$pacer_use_ok\", {}]",
            [("warn", &palette.peach), ("hot", &palette.yellow), ("crit", &palette.red)].map(|(b, c)| format!("{{ token = \"$pacer_use_{b}\"{} }}", fg(c))).join(", ")
        )),
        // stock Herdr: each row leads with the tree's lines, in their own gray token
        false => rows.extend(METRICS.iter().map(|m| group(m.1, &s.colors))),
    }
    format!("[ui.sidebar.agents]\nrows = [\n{}\n]\n", rows.iter().map(|r| format!("  {r},")).collect::<Vec<_>>().join("\n"))
}

// ── reporting ──

/// How long a bar outlives its last report, in milliseconds: six hours.
fn ttl() -> u64 {
    env_u64("HERDR_PACER_CTX_TTL_MS", 21_600_000)
}

fn ctx_cache() -> PathBuf {
    usage::state_dir().join("context.json")
}

/// The last context percentage each pane reported, so a settings change can
/// redraw it without waiting for the agent's next turn.
fn remember(pane: &str, pct: Option<u32>) {
    let path = ctx_cache();
    let mut all: Map<String, Value> =
        std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let cutoff = usage::now() - 6 * 3600;
    all.retain(|_, v| v["at"].as_i64().unwrap_or(0) > cutoff);
    match pct {
        Some(p) => drop(all.insert(pane.into(), json!({ "pct": p, "at": usage::now() }))),
        None => drop(all.remove(pane)),
    }
    let _ = std::fs::write(&path, Value::Object(all).to_string());
}

fn recalled(all: &Value, pane: &str) -> Option<u32> {
    (all[pane]["at"].as_i64()? > usage::now() - 6 * 3600).then(|| all[pane]["pct"].as_u64())?.map(|p| p as u32)
}

/// Which Claude account a pane runs on, a file per pane: the statusLine
/// writes it on every run, so it holds from the session's first line, and
/// no two panes share a read-modify-write. The default when there is none.
fn account_file(pane: &str) -> PathBuf {
    usage::state_dir().join(format!("claude-pane-{pane}"))
}

fn pane_account(pane: &str) -> String {
    std::fs::read_to_string(account_file(pane)).unwrap_or_default()
}

/// A subagent's view runs on its parent's Claude account.
pub fn share_account(parent: &str, view: &str) {
    set_pane_account(view, &pane_account(parent));
}

fn set_pane_account(pane: &str, account: &str) {
    if pane_account(pane) != account {
        let _ = usage::write_atomic(&account_file(pane), account.as_bytes());
    }
}

fn provider(agent: &str) -> Option<&'static str> {
    match agent {
        "claude" => Some("claude"),
        "codex" => Some("openai-codex"),
        "opencode" => Some("opencode-go"),
        _ => None,
    }
}

/// The windows of the account a pane's agent runs on: never another
/// account's, so a session on an account with none shows none.
fn pane_agent(rows: &[usage::Row], agent: &str, account: &str) -> Option<usage::Agent> {
    let key = provider(agent)?;
    usage::agents(rows).into_iter().find(|a| a.key == key && a.account == account)
}

/// What every pane's bars are drawn from, read once however many are drawn.
pub struct Sheet {
    s: Settings,
    rows: Vec<usage::Row>,
    width: usize,
    contexts: Value,
}

impl Sheet {
    pub fn new(rows: Vec<usage::Row>) -> Sheet {
        let contexts = std::fs::read_to_string(ctx_cache()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Sheet { s: settings::load(), rows, width: crate::tree::width(), contexts }
    }

    /// A pane's bars: its context, and the 5h and weekly windows of its agent's
    /// account. `has` is the pane as Herdr last gave it; bars it shows already
    /// are sent again only to `renew` them, since they expire.
    fn draw(&self, pane: &str, agent: &str, account: &str, has: &Value, renew: bool) -> herdr::Result<()> {
        let s = &self.s;
        let found = pane_agent(&self.rows, agent, account);
        let pct = |w: Option<&Option<usage::Row>>| w.and_then(Option::as_ref).map(|w| w.pct);
        let pcts = [recalled(&self.contexts, pane), pct(found.as_ref().map(|a| &a.five)), pct(found.as_ref().map(|a| &a.week))];
        let pcts = [0, 1, 2].map(|m| pcts[m].filter(|_| s.metrics[m]));
        // the agent tree's lines, as tree.rs reports them; none at a root with nothing under it
        let lines = has["tokens"]["pacer_lines"].as_str().unwrap_or_default();
        let map: Map<String, Value> = match s.one_line {
            true => line_tokens(lines, pcts, s),
            false => (0..3).flat_map(|m| tokens(m, pcts[m], s, lines, self.width)).collect(),
        };
        let label = account_label(agent, account, found.as_ref());
        if !renew && has["display_agent"].as_str() == label.as_deref() && map.iter().all(|(k, v)| &has["tokens"][k] == v) {
            return Ok(());
        }
        let mut params = json!({ "tokens": map });
        match label {
            Some(label) => params["display_agent"] = json!(label),
            None => params["clear_display_agent"] = json!(true),
        }
        herdr::report_metadata(pane, params, Some(ttl()))
    }

    /// Redraws an agent when the tree's lines leave its bars more or less room.
    pub fn redraw(&self, pane: &str, agent: &str, has: &Value) {
        let _ = self.draw(pane, agent, &account_of(pane, agent), has, false);
    }
}

/// The account file belongs to the pane's last Claude session, not to a codex
/// after it.
fn account_of(pane: &str, agent: &str) -> String {
    if agent == "claude" { pane_account(pane) } else { String::new() }
}

/// A Claude pane's bars, with its new context percentage when it has one.
pub fn report(pane: &str, pct: Option<u32>, account: Option<&str>, rows: Option<Vec<usage::Row>>) {
    if pct.is_some() {
        remember(pane, pct);
    }
    let Ok(has) = call("pane.get", json!({ "pane_id": pane })) else { return };
    let account = account.map_or_else(|| pane_account(pane), String::from);
    let _ = Sheet::new(rows.unwrap_or_else(usage::load)).draw(pane, "claude", &account, &has["pane"], true);
}

/// The sidebar's agent row names a second account the way the dock does
/// (claude-2 is Claude-2), so a pane shows which login it runs on. The
/// default keeps Herdr's own name.
fn account_label(agent: &str, account: &str, found: Option<&usage::Agent>) -> Option<String> {
    (agent == "claude" && !account.is_empty()).then(|| found.map_or_else(|| usage::account_title(account), |a| a.title.clone()))
}

/// Redraws every agent's bars: after a fetch, and when the settings change.
pub fn report_all() {
    let Ok(list) = call("agent.list", json!({})) else { return };
    let agents = list["agents"].as_array().cloned().unwrap_or_default();
    let panes: Vec<&str> = agents.iter().filter_map(|a| a["pane_id"].as_str()).collect();
    // a pane that is gone forgets its account; a new session in a pane says its own
    for file in std::fs::read_dir(usage::state_dir()).into_iter().flatten().flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        if name.strip_prefix("claude-pane-").is_some_and(|pane| !panes.contains(&pane)) {
            let _ = std::fs::remove_file(file.path());
        }
    }
    let sheet = Sheet::new(usage::load());
    let renew = usage::due("bars-renewed", 3600);
    if renew {
        usage::mark("bars-renewed");
    }
    for a in &agents {
        let (Some(pane), Some(agent)) = (a["pane_id"].as_str(), a["agent"].as_str()) else { continue };
        let _ = sheet.draw(pane, agent, &account_of(pane, agent), a, renew);
    }
}

// ── claude: a pass-through statusLine ──

/// Runs the statusLine command it wraps — whatever drew the line keeps
/// drawing it — and reports the context percentage from the payload on its
/// way past, with the 5h and weekly windows of the account the session runs
/// on (its CLAUDE_CONFIG_DIR). With nothing to wrap it prints nothing, so no
/// status line is shown.
pub fn statusline() -> i32 {
    let mut payload = String::new();
    let _ = std::io::stdin().read_to_string(&mut payload);
    let v = serde_json::from_str::<Value>(&payload).unwrap_or_default();
    let pct = v["context_window"]["used_percentage"].as_f64().map(|p| p.round().max(0.0) as u32);
    let dir = std::env::var("CLAUDE_CONFIG_DIR").unwrap_or_default();
    usage::saw_claude_account(&dir); // as spelled: the keychain entry is named after it
    let account = usage::claude_account(&dir);
    let inner = std::env::var("HERDR_PACER_STATUSLINE").unwrap_or_default();
    let code = if inner.is_empty() {
        0
    } else {
        let child = Command::new("sh").args(["-c", &inner]).stdin(Stdio::piped()).spawn();
        match child {
            Ok(mut child) => {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(payload.as_bytes());
                }
                child.wait().ok().and_then(|s| s.code()).unwrap_or(1)
            }
            Err(_) => 1,
        }
    };
    // after the line is out, so Claude never waits on the Herdr socket for it
    let fresh = usage::claude_from_statusline(&account, &v["rate_limits"]);
    if let Ok(pane) = std::env::var("HERDR_PANE_ID") {
        set_pane_account(&pane, &account);
        report(&pane, pct, Some(&account), fresh);
    }
    code
}

// ── claude: installing the wrapper ──

/// The settings.json of every Claude account, the default's first; a file
/// two accounts share through a link is listed once.
fn settings_paths() -> Vec<PathBuf> {
    let default = std::env::var_os("CLAUDE_SETTINGS_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".claude/settings.json"));
    let mut paths = vec![default];
    let mut real: Vec<PathBuf> = paths.iter().filter_map(|p| p.canonicalize().ok()).collect();
    for dir in usage::claude_accounts().into_iter().skip(1) {
        let path = PathBuf::from(dir).join("settings.json");
        match path.canonicalize() {
            Ok(r) if real.contains(&r) => continue,
            Ok(r) => real.push(r),
            Err(_) => {}
        }
        paths.push(path);
    }
    paths
}

pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The command a wrapped statusLine carries after HERDR_PACER_STATUSLINE=,
/// read back from its shell quoting. `None` when it is not ours.
fn wrapped_inner(command: &str) -> Option<String> {
    if !command.contains("herdr-pacer") {
        return None;
    }
    let rest = command.strip_prefix("HERDR_PACER_STATUSLINE=")?;
    let mut inner = String::new();
    let mut chars = rest.chars().peekable();
    loop {
        match chars.next()? {
            '\'' => loop {
                match chars.next()? {
                    '\'' => break,
                    c => inner.push(c),
                }
            },
            '\\' => inner.push(chars.next()?),
            ' ' => return Some(inner),
            c => inner.push(c),
        }
    }
}

/// Writes a Claude settings file read as `read`: a backup first, then the new
/// text whole, swapped in, never half written. A link (one settings file
/// shared by several config dirs) is followed, and stays a link. A file that
/// changed since it was read is left alone: Claude or the user saved it
/// meanwhile, and writing ours would lose that. The backup, if one was made.
fn save_settings(path: &std::path::Path, read: &str, body: &str) -> Result<Option<PathBuf>, String> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let fail = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let real = resolve(path).ok_or_else(|| fail(&"a chain of links too long, or a loop; nothing written"))?;
    // our own writers take turns; the check is made again just before the swap
    let lock = std::fs::File::create(usage::state_dir().join("claude-settings.lock")).map_err(|e| fail(&e))?;
    lock.lock().map_err(|e| fail(&e))?;
    let changed = || read_or(&real, "{}").as_deref() != Ok(read);
    let refuse = || format!("{}: changed while herdr-pacer was editing it; nothing written, run `herdr-pacer claude-hook install` again", path.display());
    if changed() {
        return Err(refuse());
    }
    let saved = real.exists().then(|| backup(&real)).flatten();
    // made with the file's own mode, so a private file is never readable on the way
    let mode = std::fs::metadata(&real).map_or(0o600, |m| m.permissions().mode() & 0o7777);
    let name = real.file_name().map_or_else(Default::default, |n| n.to_string_lossy().into_owned());
    // unique to this write: a crashed run's leftover is never ours to take or remove
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let tmp = real.with_file_name(format!(".{name}.herdr-pacer-{}-{nanos}.tmp", std::process::id()));
    let made = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp).map_err(|e| fail(&e))?;
    let swap = || -> std::io::Result<()> {
        let mut file = made;
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
        if changed() {
            return Err(std::io::Error::other(refuse()));
        }
        std::fs::rename(&tmp, &real)
    };
    swap().inspect_err(|_| drop(std::fs::remove_file(&tmp))).map_err(|e| fail(&e))?;
    Ok(saved)
}

/// A user's file as text, `missing` when there is none. One that is there but
/// cannot be read is an error: taken for empty, it would be written over.
pub fn read_or(path: &std::path::Path, missing: &str) -> Result<String, String> {
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(missing.into()),
        read => read.map_err(|e| format!("{}: {e}", path.display())),
    }
}

/// The file a path names, through its links, even one whose file is not
/// there yet: written through, a link stays a link. None for a loop or a
/// chain past 40 links (the kernel's own limit), never the link itself.
fn resolve(path: &std::path::Path) -> Option<PathBuf> {
    let mut at = path.to_path_buf();
    for _ in 0..40 {
        match std::fs::read_link(&at) {
            Ok(to) => at = at.parent().map_or(to.clone(), |dir| dir.join(&to)),
            Err(_) => return Some(at.canonicalize().unwrap_or(at)),
        }
    }
    None
}

/// A timestamped copy next to `path`, keeping only the newest three.
pub fn backup(path: &std::path::Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let copy = path.with_file_name(format!("{name}.bak-{}", usage::now()));
    std::fs::copy(path, &copy).ok()?;
    let dir = path.parent()?;
    let mut old: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.file_name().is_some_and(|f| f.to_string_lossy().starts_with(&format!("{name}.bak-"))))
        .collect();
    // by age, not name: older builds named their backups differently
    old.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    for stale in old.iter().rev().skip(3) {
        let _ = std::fs::remove_file(stale);
    }
    Some(copy)
}

/// install | remove | status | refresh of the statusLine wrapper in the
/// settings of every Claude account; each line names its file when there
/// is more than one.
pub fn claude_hook(action: &str) -> Result<String, String> {
    let paths = settings_paths();
    if !["install", "remove", "status", "refresh"].contains(&action) {
        return Err("usage: herdr-pacer claude-hook install | remove | status | refresh".into());
    }
    // one file that will not parse leaves the others to be done; its error names it
    let (mut out, mut failed) = (vec![], false);
    for path in &paths {
        match hook(path, action) {
            Ok(said) if paths.len() > 1 => out.push(format!("{}: {said}", path.display())),
            Ok(said) => out.push(said),
            Err(e) => {
                failed = true;
                out.push(e);
            }
        }
    }
    if failed { Err(out.join("\n")) } else { Ok(out.join("\n")) }
}

/// Our SubagentStart and SubagentStop hooks in a settings file, put in
/// (`Some` command) or taken out, by any build; the user's own stay as they
/// are. Async, so a subagent never waits on us. Whether anything changed.
fn put_subagent_hooks(settings: &mut Value, exe: Option<&str>) -> bool {
    // exactly the command we put in, from any build: '<path>/herdr-pacer' subagent start|stop
    let ours = |h: &Value| {
        let c = h["command"].as_str().unwrap_or_default();
        let exe = c.strip_suffix(" subagent start").or_else(|| c.strip_suffix(" subagent stop"));
        exe.is_some_and(|e| e.starts_with('\'') && e.ends_with("herdr-pacer'"))
    };
    let before = settings["hooks"].clone();
    // a burst of subagents takes turns on one lock: room to wait
    let hook = |exe: &str, arg: &str| json!({ "type": "command", "command": format!("{exe} subagent {arg}"), "async": true, "timeout": 60 });
    // there already, once each: left where they are, whatever other tools put after them
    let there = |event: &str, arg: &str| {
        let groups = before[event].as_array().into_iter().flatten();
        let have: Vec<&Value> = groups.flat_map(|g| g["hooks"].as_array().into_iter().flatten()).filter(|h| ours(h)).collect();
        exe.is_some_and(|exe| have == [&hook(exe, arg)])
    };
    for (event, arg) in [("SubagentStart", "start"), ("SubagentStop", "stop")] {
        if there(event, arg) {
            continue;
        }
        let mut groups = settings["hooks"][event].as_array().cloned().unwrap_or_default();
        // a group goes only when taking ours out empties it
        groups.retain_mut(|group| {
            let Some(hooks) = group["hooks"].as_array_mut() else { return true };
            let had = hooks.len();
            hooks.retain(|h| !ours(h));
            !(hooks.is_empty() && had > 0)
        });
        if let Some(exe) = exe {
            groups.push(json!({ "hooks": [hook(exe, arg)] }));
        }
        match (groups.is_empty(), settings["hooks"].as_object_mut()) {
            (true, Some(hooks)) => drop(hooks.remove(event)),
            (true, None) => {}
            (false, _) => settings["hooks"][event] = json!(groups),
        }
    }
    // taking ours out leaves no empty `hooks` behind
    if (before.is_null() || exe.is_none()) && settings["hooks"].as_object().is_some_and(|h| h.is_empty()) {
        settings.as_object_mut().map(|o| o.remove("hooks"));
    }
    settings["hooks"] != before
}

/// The wrapper in one settings file, and our subagent hooks. `refresh`
/// rewraps only a statusLine already wrapped, by any build.
fn hook(path: &std::path::Path, action: &str) -> Result<String, String> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = read_or(path, "{}")?;
    let mut settings: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let hooks = &settings["hooks"];
    let lists = ["SubagentStart", "SubagentStop"].map(|e| &hooks[e]);
    let known = settings.is_object() && (hooks.is_null() || hooks.is_object()) && lists.iter().all(|l| l.is_null() || l.as_array().is_some_and(|l| l.iter().all(Value::is_object)));
    if !known {
        return Err(format!("{}: its hooks are not laid out the way Claude Code writes them; left as it is", path.display()));
    }
    let current = settings["statusLine"]["command"].as_str().unwrap_or("").to_string();
    let inner = wrapped_inner(&current);
    let exe = std::env::current_exe().and_then(|p| p.canonicalize()).map_err(|e| e.to_string())?;
    let ours = format!("{} statusline", quote(&exe.to_string_lossy()));
    let write = |settings: &Value| -> Result<Option<PathBuf>, String> {
        let body = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())? + "\n";
        save_settings(path, &text, &body)
    };
    let show = |s: &str| if s.is_empty() { "<none>".to_string() } else { s.to_string() };
    match action {
        "status" => Ok(match &inner {
            Some(i) => format!("installed; inner command: {}", show(i)),
            None => format!("not installed; current command: {}", show(&current)),
        }),
        "refresh" if inner.is_none() => Ok("not installed; nothing to refresh".into()),
        "install" | "refresh" => {
            let inner_cmd = inner.clone().unwrap_or(current.clone());
            let command = format!("HERDR_PACER_STATUSLINE={} {ours}", quote(&inner_cmd));
            let hooks = put_subagent_hooks(&mut settings, Some(&quote(&exe.to_string_lossy())));
            if command == current && !hooks {
                return Ok(format!("already installed (inner: {})", show(&inner_cmd)));
            }
            if !settings["statusLine"].is_object() {
                settings["statusLine"] = json!({});
            }
            settings["statusLine"]["type"] = json!("command");
            settings["statusLine"]["command"] = json!(command);
            let saved = write(&settings)?;
            let verb = if inner.is_some() { "updated to this build" } else { "installed" };
            Ok(format!(
                "{verb} (backup: {})\n  statusLine still runs: {}",
                saved.map_or("none".into(), |p| p.display().to_string()),
                if inner_cmd.is_empty() { "<nothing; no status line is shown>".to_string() } else { inner_cmd }
            ))
        }
        "remove" => {
            let hooks = put_subagent_hooks(&mut settings, None);
            let Some(inner) = inner else {
                if hooks {
                    write(&settings)?;
                }
                return Ok("not installed, nothing to remove".into());
            };
            match inner.is_empty() {
                true => drop(settings.as_object_mut().map(|o| o.remove("statusLine"))),
                false => settings["statusLine"]["command"] = json!(inner),
            }
            let saved = write(&settings)?;
            Ok(format!(
                "removed (backup: {}); statusLine: {}",
                saved.map_or("none".into(), |p| p.display().to_string()),
                show(&inner)
            ))
        }
        _ => Err("usage: herdr-pacer claude-hook install | remove | status | refresh".into()),
    }
}

// ── codex and opencode: read on each turn ──

fn codex_pct(pane: &str) -> Option<u32> {
    let read = call("pane.read", json!({ "pane_id": pane, "source": "visible", "lines": 40, "strip_ansi": true })).ok()?;
    let text = read["read"]["text"].as_str().or(read["text"].as_str())?.to_string();
    // the last "Context N% left" on screen
    let left = text.match_indices("Context").filter_map(|(i, _)| {
        let rest = text[i + "Context".len()..].trim_start();
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        rest[digits.len()..].starts_with('%').then_some(())?;
        rest[digits.len() + 1..].trim_start().starts_with("left").then(|| digits.parse::<u32>().ok())?
    });
    left.last().map(|l| 100u32.saturating_sub(l))
}

fn sqlite(db: &str, query: &str, json_mode: bool) -> Option<String> {
    let mut command = Command::new("sqlite3");
    if json_mode {
        command.arg("-json");
    }
    let out = command.arg(format!("file:{db}?mode=ro")).arg(query).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn opencode_pct(cwd: &str) -> Option<u32> {
    let db = std::env::var("HERDR_PACER_OPENCODE_DB")
        .unwrap_or_else(|_| usage::xdg("XDG_DATA_HOME", ".local/share").join("opencode/opencode.db").to_string_lossy().into_owned());
    let models = std::env::var("HERDR_PACER_OPENCODE_MODELS")
        .unwrap_or_else(|_| usage::xdg("XDG_CACHE_HOME", ".cache").join("opencode/models.json").to_string_lossy().into_owned());
    let sq = |s: &str| s.replace('\'', "''");
    let session = sqlite(
        &db,
        &format!("select id from session where directory='{}' order by time_updated desc limit 1", sq(cwd)),
        false,
    )
    .filter(|s| !s.is_empty())?;
    let rows = sqlite(
        &db,
        &format!("select data from message where session_id='{}' order by time_created desc limit 8", sq(&session)),
        true,
    )?;
    // the newest turn that actually carries a token total
    let turn = serde_json::from_str::<Value>(&rows)
        .ok()?
        .as_array()?
        .iter()
        .filter_map(|r| serde_json::from_str::<Value>(r["data"].as_str()?).ok())
        .find(|d| d["tokens"]["total"].as_f64().unwrap_or(0.0) > 0.0)?;
    let total = turn["tokens"]["total"].as_f64()? as u64;
    let models: Value = serde_json::from_str(&std::fs::read_to_string(models).ok()?).ok()?;
    let limit = models[turn["providerID"].as_str()?]["models"][turn["modelID"].as_str()?]["limit"]["context"].as_u64()?;
    (limit > 0).then(|| ((total * 100 + limit / 2) / limit) as u32)
}

fn update_pane(pane: &str, agent: Option<&str>) {
    let info = call("pane.get", json!({ "pane_id": pane })).ok();
    let info = info.as_ref().map(|v| &v["pane"]);
    let agent = agent.or_else(|| info?["agent"].as_str());
    let pct = match agent {
        Some("codex") => codex_pct(pane),
        Some("opencode") => info.and_then(|i| i["foreground_cwd"].as_str().or(i["cwd"].as_str())).and_then(opencode_pct),
        _ => return, // claude reports its own; others have none
    };
    remember(pane, pct);
    let agent = agent.unwrap_or_default();
    let _ = Sheet::new(usage::load()).draw(pane, agent, "", info.unwrap_or(&Value::Null), true);
    // its 5h and weekly windows have moved, dock or no dock
    provider(agent).into_iter().for_each(usage::used);
    usage::fetch(false);
}

/// sweep | pane <id> [agent] | event
pub fn panes(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str).unwrap_or("sweep") {
        "sweep" => {
            let list = call("agent.list", json!({}))?;
            for a in list["agents"].as_array().into_iter().flatten() {
                if let (Some(pane), Some(agent @ ("codex" | "opencode"))) = (a["pane_id"].as_str(), a["agent"].as_str()) {
                    update_pane(pane, Some(agent));
                }
            }
        }
        "pane" => update_pane(args.get(1).ok_or("pane <pane_id> [agent]")?, args.get(2).map(String::as_str)),
        "event" => {
            let event = herdr::event();
            let Some(pane) = event["pane_id"].as_str().or(event["data"]["pane_id"].as_str()) else { return Ok(()) };
            // let the TUI repaint before reading it
            let settle: f64 = std::env::var("HERDR_PACER_EVENT_SETTLE").ok().and_then(|v| v.parse().ok()).unwrap_or(1.5);
            std::thread::sleep(Duration::from_secs_f64(settle));
            update_pane(pane, None);
        }
        _ => return Err("usage: herdr-pacer panes sweep | pane <pane_id> [agent] | event".into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_bucket_reported_the_rest_cleared() {
        let s = Settings::default();
        assert!(tokens(0, None, &s, "", 22).values().all(Value::is_null));
        // the rail rides in the used token; a bar that would not fit after the tree's lines goes
        assert_eq!(tokens(0, Some(36), &s, "│⠀⠀⠀│", 22)["pacer_ctx_ok"], "⠀36%", "5 of lines, 3 of dot, 4 of number, a space: 9 cells left");
        assert_eq!(tokens(0, Some(36), &s, "│⠀⠀⠀", 22)["pacer_ctx_ok"], "⠀36% ⣤⣤⣤⡄⣀⣀⣀⣀⣀⣀", "10 left: the bar fits");
        assert_eq!(tokens(0, Some(5), &s, "", 22)["pacer_ctx_ok"], "⠀ 5% ⡄⣀⣀⣀⣀⣀⣀⣀⣀⣀", "a root's keeps its column");
        assert_eq!(tokens(0, Some(36), &s, "│", 22)["pacer_lines_ctx"], "│");
        assert!(tokens(0, None, &s, "│", 22)["pacer_lines_ctx"].is_null(), "no number, no lines: the row still hides");
        let last = tokens(0, Some(36), &s, "⠀⠀⠀⠀", 22);
        assert_eq!((last["pacer_ctx_ok"].as_str(), last["pacer_lines_ctx"].as_str()), (Some("⠀    36% ⣤⣤⣤⡄⣀⣀⣀⣀⣀⣀"), None), "a blank indent rides in the value");
        let stock = tokens(0, Some(72), &s, "", 22);
        assert_eq!(stock["pacer_ctx_hot"], "⠀72% ⣤⣤⣤⣤⣤⣤⣤⣀⣀⣀");
        assert!(stock["pacer_ctx_ok"].is_null() && stock["pacer_ctx_crit"].is_null());
        let two = Settings { metrics: [true, false, true], ..s };
        assert_eq!(tokens(2, Some(50), &two, "", 22)["pacer_wk_warn"], "wk   50% ⣤⣤⣤⣤⣤⣀⣀⣀⣀⣀", "labeled beside another");
    }

    #[test]
    fn a_settings_file_is_swapped_whole_through_its_link_and_never_over_a_change() {
        let dir = std::env::temp_dir().join(format!("herdr-pacer-claude-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        let real = dir.join("a/settings.json");
        std::fs::write(&real, "{}").unwrap();
        let link = dir.join("b/settings.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        std::fs::set_permissions(&real, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        save_settings(&link, "{}", "{\"x\": 1}\n").unwrap();
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&real).unwrap().permissions()) & 0o777, 0o600, "a private file stays private");
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "the link stays a link");
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "{\"x\": 1}\n");
        assert!(save_settings(&link, "{}", "{}").is_err(), "a file changed since it was read is left alone");
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "{\"x\": 1}\n");
        // a link to a file not there yet is followed, not replaced
        let dangling = dir.join("b/next.json");
        std::os::unix::fs::symlink(dir.join("a/next.json"), &dangling).unwrap();
        save_settings(&dangling, "{}", "{}\n").unwrap();
        assert!(std::fs::symlink_metadata(&dangling).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(dir.join("a/next.json")).unwrap(), "{}\n");
        assert!(std::fs::read_dir(dir.join("a")).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp")), "no temporary file left");
        // a loop of links is refused, and left as it is
        std::os::unix::fs::symlink(dir.join("b/loop2"), dir.join("b/loop1")).unwrap();
        std::os::unix::fs::symlink(dir.join("b/loop1"), dir.join("b/loop2")).unwrap();
        assert!(save_settings(&dir.join("b/loop1"), "{}", "{}").is_err());
        assert!(std::fs::symlink_metadata(dir.join("b/loop1")).unwrap().file_type().is_symlink());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_settings_file_that_cannot_be_read_is_left_alone() {
        let dir = std::env::temp_dir().join(format!("herdr-pacer-unreadable-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (path, bytes) = (dir.join("settings.json"), b"{\"note\":\"caf\xe9\"}");
        std::fs::write(&path, bytes).unwrap();
        assert!(hook(&path, "install").is_err() && save_settings(&path, "{}", "{}").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(read_or(&dir.join("none"), "{}").as_deref(), Ok("{}"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn subagent_hooks_come_and_go_beside_the_users_own() {
        let mine = json!({ "hooks": [{ "type": "command", "command": "notify-send hi" }] });
        let wrapper = json!({ "hooks": [{ "type": "command", "command": "log; herdr-pacer subagent stop" }] });
        let empty = json!({ "matcher": "x", "hooks": [] });
        let mut settings = json!({ "statusLine": {}, "hooks": { "SubagentStop": [mine.clone(), wrapper.clone(), empty.clone()] } });
        assert!(put_subagent_hooks(&mut settings, Some("'/x/herdr-pacer'")));
        assert_eq!(settings["hooks"]["SubagentStart"][0]["hooks"][0]["command"], "'/x/herdr-pacer' subagent start");
        assert_eq!(settings["hooks"]["SubagentStop"].as_array().unwrap().len(), 4);
        assert_eq!(settings["hooks"]["SubagentStop"][3]["hooks"][0]["async"], true);
        settings["hooks"]["SubagentStart"].as_array_mut().unwrap().push(mine.clone());
        let as_is = settings.clone();
        assert!(!put_subagent_hooks(&mut settings, Some("'/x/herdr-pacer'")) && settings == as_is, "installed once, and not moved past another tool's");
        settings["hooks"]["SubagentStart"].as_array_mut().unwrap().pop();
        assert!(put_subagent_hooks(&mut settings, Some("'/y/herdr-pacer'")), "a new build replaces ours");
        assert_eq!(settings["hooks"]["SubagentStart"].as_array().unwrap().len(), 1);
        assert!(put_subagent_hooks(&mut settings, None));
        assert_eq!(settings["hooks"], json!({ "SubagentStop": [mine, wrapper, empty] }), "the user's own stay, even ones naming us");
        let mut bare = json!({});
        put_subagent_hooks(&mut bare, Some("'/x/herdr-pacer'"));
        put_subagent_hooks(&mut bare, None);
        assert_eq!(bare, json!({}), "no empty hooks left behind");
    }

    #[test]
    fn a_sidebar_in_numbers_draws_no_bar() {
        let s = Settings { sidebar_style: None, ..Settings::default() };
        assert_eq!(tokens(0, Some(42), &s, "", 22)["pacer_ctx_ok"], "⠀42%");
        assert_eq!(tokens(0, Some(95), &s, "", 22)["pacer_ctx_crit"], "⠀95%");
    }

    #[test]
    fn one_usage_line_takes_its_fullest_windows_color() {
        let d = Settings::default();
        let line = line_tokens("", [Some(17), Some(34), Some(19)], &d);
        assert_eq!(line["pacer_use_ok"], "ᶜᵗˣ17 ⁵ʰ34 ʷᵏ19");
        assert!(line["pacer_use_crit"].is_null());
        let line = line_tokens("", [Some(21), None, Some(98)], &d);
        assert_eq!(line["pacer_use_crit"], "ᶜᵗˣ21 ʷᵏ98", "a window with no number is left out");
        assert!(line["pacer_use_ok"].is_null());
        assert!(line_tokens("│", [None; 3], &d).values().all(Value::is_null), "no numbers, no line, no lines");
        assert_eq!(line_tokens("│", [Some(1), None, None], &d)["pacer_lines_use"], "│");
        let custom = Settings { levels: [25, 50, 75], ..d };
        assert_eq!(line_tokens("", [Some(30), None, None], &custom)["pacer_use_warn"], "ᶜᵗˣ30", "the chosen boundaries");
    }

    #[test]
    fn rows_take_the_chosen_colours() {
        let colors = ["#0a0b0c", "#0a0b0d", "#0a0b0e", "#0a0b0f"].map(String::from);
        let text = rows_toml(&Settings { colors, ..Settings::default() }, &crate::theme::Palette::default());
        for fg in ["#0a0b0c", "#0a0b0d", "#0a0b0e", "#0a0b0f"] {
            assert!(text.contains(&format!("fg = \"{fg}\"")), "{fg} in the rows");
        }
        assert!(!text.contains("#00af50"), "no default level colour left");
    }

    #[test]
    fn rows_fit_herdr_limits_in_either_layout() {
        for one_line in [false, true] {
            let text = rows_toml(&Settings { one_line, ..Settings::default() }, &crate::theme::Palette::default());
            let doc: toml_edit::DocumentMut = text.parse().expect("valid TOML");
            let rows = doc["ui"]["sidebar"]["agents"]["rows"].as_array().unwrap();
            assert_eq!(rows.len(), if one_line { 2 } else { 4 });
            assert!(rows.iter().all(|r| r.as_array().unwrap().len() <= 16));
        }
    }

    #[test]
    fn a_pane_shows_the_account_it_runs_on() {
        let row = |account: &str, window: &str, pct| usage::Row {
            provider: "claude".into(),
            account: account.into(),
            plan: String::new(),
            window: window.into(),
            pct,
            resets: None,
            error: None,
        };
        let rows = [row("", "5h", 90), row("/h/.claude-2", "5h", 12)];
        let five = |account| pane_agent(&rows, "claude", account).and_then(|a| a.five).map(|r| r.pct);
        assert_eq!((five(""), five("/h/.claude-2")), (Some(90), Some(12)));
        assert_eq!(five("/h/.claude-3"), None, "an account with no usage shows none, not the default's");
        assert!(pane_agent(&rows, "codex", "").is_none());
        let label = |agent, account| account_label(agent, account, pane_agent(&rows, agent, account).as_ref());
        assert_eq!(label("claude", "/h/.claude-2").as_deref(), Some("Claude-2"), "named as in the dock");
        assert_eq!(label("claude", "/h/.claude-3").as_deref(), Some("Claude-3"), "before its first usage too");
        assert_eq!((label("claude", ""), label("codex", "")), (None, None), "the default keeps Herdr's name");
    }

    #[test]
    fn wrapped_statusline_round_trips() {
        let inner = r#"bash "$HOME/.claude/cc-pacer.sh" --it's"#;
        let command = format!("HERDR_PACER_STATUSLINE={} '/x/herdr-pacer' statusline", quote(inner));
        assert_eq!(wrapped_inner(&command).as_deref(), Some(inner));
        assert_eq!(wrapped_inner("HERDR_PACER_STATUSLINE='' '/x/herdr-pacer' statusline").as_deref(), Some(""));
        assert_eq!(wrapped_inner("bash ~/.claude/cc-pacer.sh"), None);
    }
}
