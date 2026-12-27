<p align="center">
  <img src="assets/logo.svg" alt="herdr-pacer" width="640">
</p>

<p align="center">
  <a href="https://herdr.dev/plugins/"><img alt="Listed in the Herdr plugin marketplace" src="https://img.shields.io/badge/herdr-marketplace-4a9eff?style=flat-square&labelColor=15181d"></a>
  <a href="https://github.com/amali01/herdr-pacer/stargazers"><img alt="Stars" src="https://img.shields.io/github/stars/amali01/herdr-pacer?style=flat-square&labelColor=15181d&color=4a9eff"></a>
</p>

Pacing for the agents [Herdr](https://herdr.dev) runs, in three places:

- **Per session** — dotted bars under each agent row in the sidebar: that
  session's context window, and if you like the **5h** and **weekly** windows
  of the account it runs on, colored by how full they are. Claude Code, Codex,
  and OpenCode.
- **Globally** — a dock along the bottom of every tab with the **5h**,
  **weekly** and, if you want it, **monthly** windows for Codex, Claude, and
  OpenCode, same bars, same colors. The prefix key then `u` or `U`
  (`ctrl+b u`) shows or hides it; its `⚙`, `⟳` and `✕` buttons open the
  settings, refresh, and hide it with the mouse.
- **In the tab bar**, if you turn it on — a segment per agent at the right of
  Herdr's tab bar: `Claude 5h ⣤⣤⣤⣤⣤⣤ 98% · wk ⣤⣤⣀⣀⣀⣀ 34%`.

<p align="center">
  <img src="assets/demo.svg" width="960"
       alt="An animated mock of a Herdr session with the usage dock along the bottom and a context bar under each agent. The pointer clicks the dock's gear to open the settings, turns on the monthly window and three-row dots — the dock grows a row and its bars thicken — then turns on the sidebar's 5h and weekly bars, which appear under every agent. q closes the settings, and ctrl+b u hides the dock and brings it back.">
</p>

One number means the same thing wherever it appears: green below 50%, orange
50-69, yellow 70-89, red from 90 — the thresholds [cc-pacer](https://github.com/amali01/cc-pacer)
uses, so the two read alike if you run both. Billing is left out; this is
about pace.

## How it works

Context bars are pushed when a session says something
new — Claude reports itself from its status line, and for Codex and OpenCode
Herdr pokes us on `pane.agent_status_changed`, which is exactly when a turn
ends. The 5h and weekly numbers are fetched on demand, cached, and refreshed
every minute while a dock or the popup is open. Every dock and the popup share
one cache, so a dock per tab still costs one fetch a minute. Codex and OpenCode
are asked through their own CLI, which is slow to start: after an agent of theirs
ends a turn, when a window starts over, and every ten minutes otherwise, or when
you press `⟳`.

### The sidebar rows

Herdr has no plugin API for drawing in the sidebar, but agent rows accept custom
`$tokens` reported per pane, and a row whose tokens are all unreported
disappears. So the bars ride on pane metadata, and show up only for sessions
that report one — and only for what the settings turn on.

```
ctx  58% ⣤⣤⣤⣤⣤⣤⣀⣀⣀⣀      a row each                ᶜᵗˣ58 ⁵ʰ13 ʷᵏ49    one line
5h   13% ⣤⡄⣀⣀⣀⣀⣀⣀⣀⣀
wk   49% ⣤⣤⣤⣤⣤⣀⣀⣀⣀⣀
```

On one line the numbers stand alone, in the color of the fullest window. With a
row each, a bar that would not fit after the agent tree's lines shows its
percentage alone. Each bar draws in one color, its filled and empty part alike:
Herdr puts `" · "` between two tokens of a row, which would run through the
middle of a bar drawn as two.

### The usage dock

Herdr gives plugins no room of their own outside the tab, so the dock is an
ordinary pane that `herdr-pacer ensure` keeps along the bottom with ordinary API
calls. The approach is [herdr-sidebar](https://github.com/alexarthurs/herdr-sidebar)'s.

- **Where it goes.** Under everything else in the tab, as wide as the tab. Your
  splits, their sizes and your focus stay as they were, and nothing running in
  them restarts: panes side by side step out into tabs of their own for a moment
  while the dock goes in. A bottom row of only a few lines is not squeezed; the
  dock goes under the rows above it too.
- **Size.** A row per window it shows, a title row, and the pane border, kept as
  the terminal is resized. Drag the border for another height: it stays until
  the windows it shows change or the dock is opened anew. Herdr gives no pane less than a tenth of its
  split, so on a tall terminal the dock is a little higher.
- **Responsive.** Each agent is a column, and a column gives up detail as the
  dock narrows or the agents multiply: the reset time first, then bar cells,
  then the bar itself (`5h 97%`). When even the numbers do not fit, it shows
  the agents that do and a `+N` for the rest.
- **Show and hide** apply to every tab: `prefix+u` or `prefix+U`, or `✕` on
  the dock. Nothing else is bound, so `ctrl+u` still reaches your shell. Shown
  again, it comes back in every tab at once, except where panes of yours would
  have to step out for it: those get it when you visit, so nothing of yours moves
  behind your back.
- **Never in the way.** Close the last pane of a tab and its dock goes too, and
  the tab with it.

The full popup is still there as the `herdr-pacer.open` action.

### The tab bar

Off until you pick agents for it in the settings. Each agent then gets a
`[ui] tab_bar_right` command in `config.toml` — Herdr's own way to put text in
the tab bar — which it runs every 30 seconds and shows the last line of. The
inspiration is [herdr-status-ui-bar](https://github.com/speardragon/herdr-status-ui-bar);
the segments are drawn by the same binary from the same cache as the dock.

- **Plain text.** Herdr strips color from the tab bar, so the bar's shape
  carries how full a window is; `numbers` drops it for `Claude 5h 98% · wk 34%`.
- **Your own entries stay.** A zoom indicator, a clock or another plugin's
  widget in `tab_bar_right` keeps its place; herdr-pacer's go last, and all of
  them come out again when no agent is on.

### The agent tree

An orchestrator that starts other agents can show who started whom. It names
itself as the parent on the worker's pane before it starts the worker:

```sh
herdr pane report-metadata <pane> --source orchestrator --token pacer_parent=$HERDR_PANE_ID
```

The Agents list (its header reads `tree`) then gives each agent one line,
each worker under the agent that started it: its branch, Herdr's own status
circle, its name, its repo, and its account in superscript. A repo's agents
sit together, its worktrees included. An orchestrator goes by its repo
(`gh-dash orch`, numbered when one repo runs several), and so does a
session nobody named, which Herdr would call by its harness alone
(`herdr-pacer`, or `herdr-pacer 1` and `herdr-pacer 2` beside another); the
harness still shows in superscript. A worker leaves out the repo its parent
already shows. Superscript can render unevenly in some fonts: `"sidebar": { "account": "plain" }`
in `settings.json` writes the account as stored (default `"tiny"`). With the usage on one line, the tree
runs on through it, the labels in superscript so it fits:

```
○ gh-dash orch · ᶜˡᵃᵘᵈᵉ⁻³
  │ ᶜᵗˣ24 ⁵ʰ36 ʷᵏ15
  ├ · ● orch-u2 · ᶜˡᵃᵘᵈᵉ⁻³
  │     ᶜᵗˣ21 ⁵ʰ36 ʷᵏ15
  └ · ● docs · herdr-pacer ᶜᵒᵈᵉˣ
        ᶜᵗˣ29 ʷᵏ98
○ claude · gh-dash ᶜˡᵃᵘᵈᵉ
  ᶜᵗˣ28 ⁵ʰ36 ʷᵏ15
```

The colors are Herdr's: the circle is the one it draws, in your theme's status
colors, the name takes the color Herdr gives agent names, and the tree's lines
stay gray. The one-line usage is gray while every window is fine and takes the
theme's peach, yellow or red as its fullest window gets high.

Claude Code's own subagents run inside its process, so Herdr never lists
them. `claude-hook install` (which `setup` runs) adds Claude's
SubagentStart and SubagentStop hooks, async, beside any of yours; they do
nothing until you turn on **Subagents: own panes** in the settings popup,
off by default since it opens a tab. Each subagent then gets a pane of its own in its workspace's `subagents` tab: a
live view of its task, its tool calls and what it says. That pane is listed
as an agent under the one that started it, named after its task, with its
own circle and context bar on its parent's account, and a click takes you
to it. It is a view: you watch the subagent there, and message it from its
parent's session. The pane closes the moment the subagent stops, and the
tab with its last one. `claude-hook remove` takes the hooks out again.

With several reviews running, each spending many subagents, the list gets
long: the prefix key then `a` (`ctrl+b a`; setup binds it unless the key is
yours) takes Claude's subagents out of the Agents list, each agent showing
how many it has (`● claude ⁺⁴`), and puts them back. A toast says
which, and the panel's header reads `tree, subs hidden` while they are out. A session that only
uses subagents keeps its own name; `repo orch` is for one that starts
workers of its own.

An agent nobody started is a row of its own, as is a
worker whose parent has closed. The tree sort stays out of the way when
`[ui] agent_panel_sort` is `"priority"`. Known limit: restarting the Herdr
server forgets who started whom; agents started after that line up again.

### Settings

`⚙` on the dock (or the `herdr-pacer.settings` action) opens a popup; click an
option or move with the arrows and press space. Every change applies at once.
The agents are listed in the order the dock, the popup and the tab bar show
them; `<` and `>` (or shift ←→) move the focused agent along.

```
Usage dock
  Agents     [x] Codex    [x] Claude   [x] OpenCode
  Windows    [x] 5h       [x] Weekly   [ ] Monthly
  Style      (•) Dots   ( ) Bar   ( ) Blocks  ( ) Slants
  Rows       ( ) 1 row    (•) 2 rows   ( ) 3 rows       ⣤⣤⣤⣤⣤⣀⣀⣀ 64%
Agent sidebar
  Show       [x] Context  [ ] 5h       [ ] Weekly
  Layout     (•) a row each            ( ) one line
  Style      (•) Dots   ( ) Bar   ( ) Blocks  ( ) Slants  ( ) numbers
  Rows       ( ) 1 row    (•) 2 rows   ( ) 3 rows       ⣤⣤⣤⣤⣤⣀⣀⣀ 64%
  Subagents  [ ] own panes
Tab bar
  Show       [ ] Codex    [ ] Claude   [ ] OpenCode
  Windows    [x] 5h       [x] Weekly   [ ] Monthly
  Style      (•) Dots   ( ) Bar   ( ) Blocks  ( ) Slants  ( ) numbers
  Rows       ( ) 1 row    (•) 2 rows   ( ) 3 rows       ⣤⣤⣤⣤⣤⣀⣀⣀ 64%
```

Each place draws its bars in a style of its own. The row under **Style** is
named for what it changes in that style, and a preview beside it shows the
result before you close the popup:

| Style | The row under it | Choices |
|---|---|---|
| **Dots** | Rows — how many dot rows | `⣀⣀⣀⣀` 1 row · `⣤⣤⣤⣀` 2 rows · `⣶⣶⣶⣀` 3 rows |
| **Bar** | Thickness | `▂▂▂▁` thin · `▄▄▄▁` medium · `▆▆▆▁` thick |
| **Blocks** | Shade — how solid the fill is | `▒▒▒░` light · `▓▓▓░` medium · `███░` solid |
| **Slants** | Size | `▰▰▰▱` — one size |

The tab bar and the sidebar also offer **numbers**, the percentages alone. Every style but
one-row Dots draws the empty part in a different shape from the filled one, so a
bar still reads in the tab bar, where Herdr allows no color.

The sidebar's 5h and weekly bars are the account's, so a Claude session
shows Claude's windows and a Codex session Codex's; they refresh on each agent
turn, dock or no dock. The choices live in `settings.json` in the plugin's config
directory (`herdr plugin config-dir herdr-pacer`); switching the layout rewrites
the sidebar rows in `config.toml` and reloads Herdr.

The usage levels are in the same file under `"levels"`. `"at"` holds the three
boundaries in percent, warn, hot and crit: `[50, 70, 90]` by default, so a bar
is green below 50%. `"colors"` holds the `#rrggbb` colours of ok, warn, hot and
crit: `["#00af50", "#ffb055", "#e6c800", "#ff5555"]` by default. The popup has no
entry for them: after editing either, run `herdr-pacer setup` (or
`herdr plugin action invoke herdr-pacer.setup`), which rewrites the sidebar rows
in `config.toml` with the new colours and restarts the docks. If `at` is not
three ascending numbers from 0 to 100, or `colors` is not four `#rrggbb`
colours, the whole entry is ignored and the defaults are used. The sidebar's
one-line layout keeps the colours of Herdr's theme; its boundaries still follow
`"at"`.

### More than one Claude account

Claude Code keeps a login per config directory: start it with
`CLAUDE_CONFIG_DIR=~/.claude-2 claude` and that session runs on a second
account, with its own 5h and weekly windows. herdr-pacer shows each account
apart:

- **The dock, the popup and the tab bar** give every account its own column,
  section or segment, side by side where Claude sits in the order and named
  after its directory: `~/.claude-2` is **Claude-2**, `~/.claude-work`
  **Claude-work**. The Claude switches in the settings cover all of them. When
  two accounts' bars would not fit the tab bar's 80 characters, its segment
  shows the numbers alone.
- **The sidebar's 5h and weekly bars** are the windows of the account that
  session runs on, never another account's.
- **The sidebar's agent row** names a second account the way the dock does: a
  pane on `~/.claude-2` reads **Claude-2** where Herdr would say `claude`. A
  session on the default account keeps Herdr's own name.

A session tells herdr-pacer its account through the statusLine, so a directory
shows up the first time a session runs with it, and stays. To show an account
before any session has run on it, list its directory in `settings.json`, spelled
the way you set `CLAUDE_CONFIG_DIR`:

```json
"claude": { "config_dirs": ["~/.claude-2"] }
```

A directory that no longer exists is skipped, and so is an account that is not
signed in. `setup` and the `claude-hook` actions wrap the statusLine in every
account's `settings.json`; a file two accounts share through a link is wrapped
once.

## Install and update

herdr-pacer is one Rust binary, built by Herdr from source on install and on
update, so it needs a Rust toolchain (1.89 or newer; [rustup](https://rustup.rs))
and Herdr 0.9.5 or newer. `sqlite3` only if you want OpenCode's context bar.
Nothing else — herdr-pacer talks to Herdr over its socket and to each provider
on its own.

```sh
herdr plugin install amali01/herdr-pacer
herdr plugin action invoke herdr-pacer.setup
```

**Updating.** `herdr plugin action invoke herdr-pacer.update` compares the
installed version with the one on GitHub and installs it only when it is newer.
The old version keeps running if the build fails. The first hook the new build
runs migrates the rest by itself, once: it rewraps the Claude statusLine, brings
the sidebar rows and keys in `config.toml` up to date, and restarts the docks.
There is no need to run `setup` again.

- Coming from 0.8 or older, run the install command again, then `setup`,
  and take any `herdr-pacer.dock-collapse` or
  `herdr-pacer.open` key you no longer want out of `config.toml`.
- If you linked a checkout (`herdr plugin link`), Herdr will not install over
  it: `herdr plugin unlink herdr-pacer` first, or pull and
  `cargo build --release` in the checkout.

Or work from a clone, which is also how you'd hack on it:

```sh
git clone https://github.com/amali01/herdr-pacer.git
cd herdr-pacer
cargo build --release
herdr plugin link .
target/release/herdr-pacer setup
```

`setup` is idempotent, backs up every file it touches, and:

1. wraps the Claude Code statusLine with `herdr-pacer statusline`,
2. adds the sidebar bar rows, the dock and subagents keys, and the tab bar
   commands you turned on to `config.toml`, and
3. reloads Herdr and restarts the docks, so they run the new build.

The wrapper is a pass-through: **whatever already drew your status line keeps
drawing it**, and the wrapper only reads the context percentage and the 5h and
weekly windows out of the payload on its way past. If nothing was there before, it prints nothing and
no status line is shown. `herdr-pacer claude-hook remove` puts the original
command back.

## Where the numbers come from

| Reading | Source | Needs |
|---|---|---|
| Claude context | the statusLine payload (`context_window.used_percentage`) | the wrapper installed |
| Claude 5h / weekly, while a session runs | the statusLine payload (`rate_limits`), kept for that session's account | the wrapper installed |
| Codex context | the composer footer — `pane.read` picks up the `Context N% left` the TUI already prints | nothing |
| OpenCode context | its SQLite: the last turn's `tokens.total` for the session in that pane's directory, over the model's context limit from opencode's models cache | `sqlite3` |
| Codex 5h / weekly | `codex app-server` → `account/rateLimits/read` | signed-in `codex` CLI |
| Claude 5h / weekly, otherwise | `api.anthropic.com/api/oauth/usage`, with each account's own login: `CLAUDE_CODE_OAUTH_TOKEN` for the default one, `.credentials.json` in its config directory, or the keychain entry Claude Code names after that directory | signed-in Claude Code |
| OpenCode 5h / weekly | `omp usage --json` | `omp` on `PATH` |

A startup sweep covers sessions that were already running when Herdr started.

No credential file is written, and the Claude bearer token never leaves the
process: the request is made in-process, not by a command whose arguments
anyone can list. The OpenCode database is opened read-only.

## Knobs

| Env var | Default | Meaning |
|---|---|---|
| `HERDR_PACER_CTX_CELLS` | `10` | Width of a sidebar bar, in cells, when each metric has its own row |
| `HERDR_PACER_BAR_CELLS` | `20` | Width of the bars in the popup (docks fit theirs to the pane) |
| `HERDR_PACER_CTX_TTL_MS` | `21600000` (6h) | How long a session's bar outlives its last refresh |
| `HERDR_PACER_EVENT_SETTLE` | `1.5` | Seconds to let a TUI repaint before reading it |
| `HERDR_PACER_OPENCODE_DB` | `~/.local/share/opencode/opencode.db` | OpenCode's database |
| `HERDR_PACER_OPENCODE_MODELS` | `~/.cache/opencode/models.json` | Where context limits come from |
| `HERDR_PACER_REFRESH_SECONDS` | `60` | Dock and popup auto-refresh |
| `HERDR_PACER_CLAUDE_REFRESH` | `300` | Seconds before we fetch Claude usage ourselves |
| `HERDR_PACER_STATE_DIR` | `$XDG_STATE_HOME/herdr/plugins/herdr-pacer` | Where the caches are kept |

## Credits

- [Kamyil/herdr-usage-popup](https://github.com/Kamyil/herdr-usage-popup) — provider collectors.
- [amali01/cc-pacer](https://github.com/amali01/cc-pacer) — where the Claude usage
  endpoint and the color thresholds came from. **Not a dependency:** herdr-pacer
  fetches usage itself, and if cc-pacer is drawing your status line the wrapper
  leaves it drawing it.

MIT
