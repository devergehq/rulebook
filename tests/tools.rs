//! A session that is open during an update goes on calling the tools as the version before described them. So every
//! such call must still work, or be refused with an error that names what is needed now. `tests/tools` holds the tool
//! list of each version. After a change of version or of a tool, `SAVE_TOOLS=1 cargo test --test tools` writes the list
//! of this one. Never change the list of a version that is out.
mod common;
use common::Book;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::TempDir;

thread_local! {
    static SEED: Seed = Seed::new();
}

struct Seed(TempDir);

impl Seed {
    fn db(&self) -> PathBuf {
        self.0.path().join("r.db")
    }
    /// The same store in a folder of its own.
    fn copy(&self) -> Self {
        let to = tempfile::tempdir().unwrap();
        for f in std::fs::read_dir(self.0.path()).unwrap().map(Result::unwrap) {
            std::fs::copy(f.path(), to.path().join(f.file_name())).unwrap();
        }
        Self(to)
    }
    fn cmd(&self, first: &str) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_rulebook"));
        c.current_dir(self.0.path()).env("RULEBOOK_DB", self.db()).env("RULEBOOK_AGENT", "tester").arg(first);
        c.env("RULEBOOK_FLOOR", self.0.path().join("floor")).env("HOME", self.0.path()).env_remove("MILLRYTE_CALLER");
        c
    }
    /// R1 is active and R2 is proposed. The Floor is a stand-in with post #42.
    fn new() -> Self {
        let b = Book::new();
        b.propose("One", "build", "everywhere");
        b.propose("Two", "build", "everywhere");
        b.fake_floor();
        let p = b.serve();
        let t = p.choose();
        assert_eq!(p.decide(&b, &t, 1, "activate", json!({})).0, 200);
        drop(p);
        Self(b.0)
    }
    fn ask(&self, method: &str, params: Value) -> Value {
        let mut c = self.cmd("mcp").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let m = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        writeln!(c.stdin.take().unwrap(), "{m}").unwrap();
        let o = c.wait_with_output().unwrap();
        serde_json::from_slice::<Value>(&o.stdout).unwrap()["result"].clone()
    }
    fn tools(&self) -> Vec<Value> {
        self.ask("tools/list", json!({}))["tools"].as_array().unwrap().clone()
    }
    /// The answer, and whether it is an error.
    fn call(&self, name: &str, args: &Value) -> (String, bool) {
        let r = self.ask("tools/call", json!({ "name": name, "arguments": args }));
        (r["content"][0]["text"].as_str().unwrap().to_string(), r["isError"] == true)
    }
}

/// Calls that work in the version before.
fn calls() -> Vec<(&'static str, Value)> {
    vec![
        ("rulebook_for", json!({ "project": "bakery", "stage": "build" })),
        ("rulebook_for", json!({ "project": "bakery", "stage": "build", "proposed": true })),
        ("rulebook_list", json!({})),
        ("rulebook_list", json!({ "state": "active", "project": "bakery" })),
        ("rulebook_show", json!({ "rule": "R1" })),
        (
            "rulebook_propose",
            json!({ "statement": "Three", "prevents": "p", "stages": ["review"], "scope": "bakery", "evidence": ["o/r#3"] }),
        ),
        (
            "rulebook_propose",
            json!({ "statement": "Three", "prevents": "p", "stages": ["review"], "scope": "bakery", "why": "twice", "from_post": 42 }),
        ),
        ("rulebook_reword", json!({ "rule": "R2", "statement": "Two, better", "prevents": "q" })),
        ("rulebook_reword", json!({ "rule": "R2", "stages": ["design", "review"], "scope": "bakery" })),
        ("rulebook_evidence", json!({ "rule": "R1", "text": "o/r#4 | again" })),
        ("rulebook_argue", json!({ "rule": "R1", "text": "Too wide" })),
        ("rulebook_used", json!({ "rule": "R1", "helped": true, "on": "o/r#5", "note": "Found it early" })),
        ("rulebook_guide", json!({})),
    ]
}

fn misfits() -> Vec<(&'static str, Value, &'static str)> {
    let used = json!({ "rule": "R1", "helped": "yes", "on": "o/r#5", "note": "n" });
    vec![
        (
            "rulebook_reword",
            json!({ "rule": "R2", "statement": "Better", "stage": "design" }),
            "`stage` is not an argument",
        ),
        ("rulebook_reword", json!({ "rule": "R2", "stages": "design" }), "`stages` must be of type list of strings"),
        ("rulebook_used", used, "`helped` must be of type boolean"),
        ("rulebook_show", json!({ "rule": 1 }), "`rule` must be of type string"),
        ("rulebook_argue", json!({ "rule": "R1" }), "`text` is needed"),
        ("rulebook_show", json!("R1"), "The arguments must be an object"),
        ("rulebook_activate", json!({ "rule": "R2" }), "`rulebook_propose`"),
    ]
}

const NULL: (&str, &str) =
    ("rulebook_reword", r#"{ "rule": "R2", "statement": "Better", "stages": null, "scope": null }"#);

/// Every row of every table, to see that nothing was done.
fn rows(db: &Path) -> Vec<String> {
    let c = rusqlite::Connection::open(db).unwrap();
    let mut q = c.prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name").unwrap();
    let tables: Vec<String> = q.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    let mut all = Vec::new();
    for t in tables {
        let mut q = c.prepare(&format!("SELECT * FROM \"{t}\"")).unwrap();
        let n = q.column_count();
        let row = |r: &rusqlite::Row| Ok((0..n).map(|i| format!("{:?} ", r.get_ref(i).unwrap())).collect::<String>());
        all.extend(q.query_map([], row).unwrap().map(|r| format!("{t}: {}", r.unwrap())));
    }
    all
}

fn number(version: &str) -> Vec<u32> {
    version.split('.').map(|n| n.parse().unwrap()).collect()
}

fn list_of(version: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tools").join(format!("{version}.json"))
}

fn read(version: &str) -> Vec<Value> {
    serde_json::from_slice(&std::fs::read(list_of(version)).unwrap()).unwrap()
}

/// The newest version below this one that has a list.
fn before() -> String {
    let files = std::fs::read_dir(list_of("0").parent().unwrap()).unwrap();
    let names = files.filter_map(|f| f.unwrap().file_name().to_str()?.strip_suffix(".json").map(str::to_string));
    let now = number(env!("CARGO_PKG_VERSION"));
    names.filter(|v| number(v) < now).max_by_key(|v| number(v)).expect("the list of the version before")
}

fn tool<'a>(tools: &'a [Value], name: &str) -> Option<&'a Value> {
    tools.iter().find(|t| t["name"] == name)
}

fn needs(t: &Value, k: &str) -> bool {
    t["inputSchema"]["required"].as_array().unwrap().iter().any(|r| r == k)
}

/// What an error must name, given what the tools are now: what the call still lacks, and what no longer fits. `None`
/// if the call fits, and must work.
fn must_name(old: &Value, now: Option<&Value>, args: &Value) -> Option<Vec<String>> {
    let Some(now) = now else { return Some(vec![]) };
    let (was, is) = (&old["inputSchema"]["properties"], &now["inputSchema"]["properties"]);
    let mut wrong: Vec<String> =
        args.as_object().unwrap().keys().filter(|k| is[*k]["type"] != was[*k]["type"]).cloned().collect();
    wrong.extend(is.as_object().unwrap().keys().filter(|k| needs(now, k) && args[*k].is_null()).cloned());
    if wrong.is_empty() {
        return None;
    }
    // What takes the place of an argument that is gone can only be one that the call does not have.
    wrong.extend(is.as_object().unwrap().keys().filter(|k| args[*k].is_null()).cloned());
    Some(wrong)
}

#[test]
fn the_list_of_this_version_is_kept() {
    let now = SEED.with(|s| s.tools());
    let file = list_of(env!("CARGO_PKG_VERSION"));
    if std::env::var_os("SAVE_TOOLS").is_some() {
        std::fs::write(&file, format!("{}\n", serde_json::to_string_pretty(&now).unwrap())).unwrap();
    }
    let kept = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Vec<Value>>(&b).ok());
    assert!(
        kept == Some(now),
        "{} is not what the tools are. Run SAVE_TOOLS=1 cargo test --test tools",
        file.display()
    );
}

#[test]
fn a_session_that_was_open_before_the_update_is_still_understood() {
    let (old, now) = (read(&before()), SEED.with(|s| s.tools()));
    let calls = calls();
    // The calls cover the version before: each argument is given in one, and left out in another if it may be.
    for t in &old {
        let name = t["name"].as_str().unwrap();
        let of_it: Vec<&Value> = calls.iter().filter(|c| c.0 == name).map(|c| &c.1).collect();
        assert!(!of_it.is_empty(), "{name} is not called here");
        for k in t["inputSchema"]["properties"].as_object().unwrap().keys() {
            assert!(of_it.iter().any(|a| !a[k].is_null()), "{name} is not called with {k}");
            assert!(needs(t, k) || of_it.iter().any(|a| a[k].is_null()), "{name} is not called without {k}");
        }
    }
    for (name, args) in &calls {
        let t = tool(&old, name).unwrap_or_else(|| panic!("{name} was not a tool"));
        for k in args.as_object().unwrap().keys() {
            assert!(t["inputSchema"]["properties"][k].is_object(), "{name} did not take {k}");
        }
        let s = SEED.with(|s| s.copy());
        let had = rows(&s.db());
        let (text, refused) = s.call(name, args);
        let Some(named) = must_name(t, tool(&now, name), args) else {
            assert!(!refused, "{name} {args}: {text}");
            continue;
        };
        if refused {
            assert!(text.contains("Nothing was done") && rows(&s.db()) == had, "{name} {args}: {text}");
            for k in named {
                assert!(text.contains(&format!("`{k}`")), "{name} {args}: the error does not name {k}: {text}");
            }
            if tool(&now, name).is_none() {
                let one = now.iter().any(|t| text.contains(&format!("`{}`", t["name"].as_str().unwrap())));
                assert!(one, "{name} is gone, and the error does not say what to use: {text}");
            }
        }
    }
}

#[test]
fn an_argument_that_a_tool_does_not_know_is_refused() {
    let calls = calls();
    for t in SEED.with(|s| s.tools()) {
        let name = t["name"].as_str().unwrap();
        let mut args = calls.iter().find(|c| c.0 == name).map_or(json!({}), |c| c.1.clone());
        args["nonsense"] = json!("x");
        let s = SEED.with(|s| s.copy());
        let had = rows(&s.db());
        let (text, refused) = s.call(name, &args);
        assert!(refused && text.contains("`nonsense`") && text.contains("Nothing was done"), "{name}: {text}");
        assert_eq!(rows(&s.db()), had, "{name}");
        for k in t["inputSchema"]["properties"].as_object().unwrap().keys() {
            assert!(text.contains(&format!("`{k}`")), "{name}: the error does not name {k}: {text}");
        }
    }
}

#[test]
fn a_call_that_does_not_fit_is_refused() {
    for (name, args, says) in misfits() {
        let s = SEED.with(|s| s.copy());
        let had = rows(&s.db());
        let (text, refused) = s.call(name, &args);
        assert!(refused && text.contains(says) && text.contains("Nothing was done"), "{name} {args}: {text}");
        assert_eq!(rows(&s.db()), had, "{name} {args}");
    }
    let (name, args) = NULL;
    let (text, refused) = SEED.with(|s| s.copy()).call(name, &serde_json::from_str(args).unwrap());
    assert!(!refused, "null counts as left out: {text}");
}

/// What in this text is for a shell: a command of the program or of the Floor, or a flag. An agent with only the tools
/// has none.
fn for_a_shell(text: &str) -> Vec<String> {
    let help = Command::new(env!("CARGO_BIN_EXE_rulebook")).arg("--help").output().unwrap();
    let help = String::from_utf8(help.stdout).unwrap();
    let list = help.split("Commands:").nth(1).unwrap().split("Options:").next().unwrap();
    let commands: Vec<&str> = list
        .lines()
        .filter(|l| l.starts_with("  ") && !l.starts_with("   "))
        .filter_map(|l| l.split(' ').nth(2))
        .collect();
    assert!(commands.contains(&"for") && commands.contains(&"applied"), "{commands:?}");
    let words: Vec<&str> = text.split(|c: char| c.is_whitespace() || "`(),.:;\"".contains(c)).collect();
    let named = words
        .windows(2)
        .filter(|w| (w[0] == "rulebook" && commands.contains(&w[1])) || (w[0] == "floor" && w[1] == "join"))
        .map(|w| w.join(" "));
    let flags = words.iter().filter(|w| w.starts_with("--") && w.len() > 2).map(|w| w.to_string());
    named.chain(flags).collect()
}

#[test]
fn no_answer_to_a_tool_names_a_shell_command() {
    assert_eq!(for_a_shell("`rulebook applied R7 --on x`, rulebook_used"), ["rulebook applied", "--on"]);
    let look = |s: &Seed, name: &str, args: Value, says: &str| {
        let (text, _) = s.call(name, &args);
        assert!(text.contains(says), "{name} {args} does not say {says:?}: {text}");
        assert!(for_a_shell(&text).is_empty(), "{name} {args} names {:?}: {text}", for_a_shell(&text));
        for word in text.split(|c: char| !(c.is_ascii_lowercase() || c == '_')).filter(|w| w.starts_with("rulebook_")) {
            let there = word == name || s.tools().iter().any(|t| t["name"] == word);
            assert!(there, "{name} {args} names {word}, which is no tool");
        }
    };
    for (name, args) in calls() {
        look(&SEED.with(|s| s.copy()), name, args, "");
    }
    for (name, args, says) in misfits() {
        look(&SEED.with(|s| s.copy()), name, args, says);
    }

    let s = SEED.with(|s| s.copy());
    look(&s, "rulebook_for", json!({ "project": "bakery", "stage": "build" }), "`rulebook_used`");
    look(&s, "rulebook_for", json!({ "project": "bakery", "stage": "build" }), "`proposed` shows them");
    look(&s, "rulebook_for", json!({ "project": "bakery", "stage": "baking" }), "not a stage");
    look(&s, "rulebook_show", json!({ "rule": "R9" }), "no rule R9");
    look(&s, "rulebook_reword", json!({ "rule": "R1", "statement": "Mine" }), "Only the user");

    // The proposal is told to the Floor, where agents with and without a shell read it.
    let from_post = calls().into_iter().find(|c| !c.1["from_post"].is_null()).unwrap().1;
    look(&s, "rulebook_propose", from_post.clone(), "now links to it");
    let posted = std::fs::read_to_string(s.0.path().join("posted")).unwrap();
    let posted = posted.split_once("reply 42 ").unwrap().1;
    assert!(posted.contains("in the rulebook") && for_a_shell(posted).is_empty(), "{posted}");

    // The Floor refuses the reply, in the words of its command line.
    let s = SEED.with(|s| s.copy());
    let floor = std::fs::read_to_string(s.0.path().join("floor")).unwrap();
    let no = "not on the Floor yet: run `floor join --project <project> --area <short name>`";
    let floor = format!("{}else echo '{{\"error\":\"{no}\"}}'; fi\n", floor.split_once("else").unwrap().0);
    std::fs::write(s.0.path().join("floor"), &floor).unwrap();
    look(&s, "rulebook_propose", from_post.clone(), "`floor_join`");

    // Only that sentence is replaced: what comes after it stays.
    let s = SEED.with(|s| s.copy());
    std::fs::write(s.0.path().join("floor"), &floor).unwrap();
    let mut first = from_post.clone();
    first["statement"] = json!("Three loaves");
    first.as_object_mut().unwrap().remove("from_post");
    first["evidence"] = json!(["o/r#3"]);
    look(&s, "rulebook_propose", first, "Proposed as R3");
    let (text, _) = s.call("rulebook_propose", &from_post);
    assert!(text.contains("`floor_join`") && text.contains("R3 (proposed) Three loaves"), "{text}");
    assert!(for_a_shell(&text).is_empty(), "{text}");
}

#[test]
fn a_rule_that_quotes_the_floors_refusal_is_shown_in_full() {
    let s = SEED.with(|s| s.copy());
    let quote = "It said: the Floor said: not on the Floor yet: run it again. The end of the quote";
    for text in [quote, "A second argument"] {
        assert!(!s.call("rulebook_argue", &json!({ "rule": "R1", "text": text })).1);
    }
    let (text, _) = s.call("rulebook_show", &json!({ "rule": "R1" }));
    for part in [quote, "A second argument", "HISTORY"] {
        assert!(text.contains(part), "{part:?} is missing: {text}");
    }
}

#[test]
fn the_two_guides_have_the_same_parts() {
    let parts = |g: &str| g.lines().filter(|l| l.starts_with('#')).map(str::to_string).collect::<Vec<_>>();
    let o = SEED.with(|s| s.cmd("guide").output().unwrap());
    let (tools, _) = SEED.with(|s| s.call("rulebook_guide", &json!({})));
    assert_eq!(parts(&tools), parts(&String::from_utf8(o.stdout).unwrap()));
    for t in SEED.with(|s| s.tools()) {
        let name = t["name"].as_str().unwrap();
        assert!(name == "rulebook_guide" || tools.contains(name), "the guide leaves out {name}");
    }
}
