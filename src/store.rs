//! The SQLite store. A rule is the sum of its events, and events are append-only, so the history is
//! the record itself. The user's decisions are signed; see `owner.rs`.
use crate::caller::{Caller, From, Mac};
use crate::owner::{self, Owner};
use crate::render::By;
use crate::{millryte, Res};
use rusqlite::{params, Connection, ErrorCode, OpenFlags, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const STAGES: [&str; 4] = ["design", "build", "integrate", "review"];
pub const EVERYWHERE: &str = "everywhere";
/// Rules are read every time, so they are short, and there are few of them.
pub const MAX_LINE: usize = 280;
pub const MAX_ACTIVE: usize = 12;
const MAX_TEXT: usize = 4_000;
const VERSION: i64 = 2;

const SCHEMA: &str = "
CREATE TABLE rules (id INTEGER PRIMARY KEY, created_at TEXT NOT NULL DEFAULT (datetime('now')));
CREATE TABLE events (
  id INTEGER PRIMARY KEY, rule_id INTEGER NOT NULL REFERENCES rules(id), at TEXT NOT NULL,
  by_whom TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN
    ('proposed','reworded','evidence','argued','applied','hindered','activated','edited','retired')),
  data TEXT NOT NULL, sig TEXT);
CREATE INDEX events_by_rule ON events(rule_id);
CREATE TABLE names (name TEXT PRIMARY KEY, project TEXT NOT NULL, by_whom TEXT NOT NULL);
CREATE TABLE owner (id INTEGER PRIMARY KEY CHECK (id=1), salt TEXT NOT NULL, public_key TEXT NOT NULL,
  created_at TEXT NOT NULL DEFAULT (datetime('now')));
CREATE TRIGGER events_no_update BEFORE UPDATE ON events BEGIN SELECT RAISE(ABORT,'history is append-only'); END;
CREATE TRIGGER events_no_delete BEFORE DELETE ON events BEGIN SELECT RAISE(ABORT,'history is append-only'); END;
CREATE TRIGGER rules_no_delete BEFORE DELETE ON rules BEGIN SELECT RAISE(ABORT,'history is append-only'); END;
CREATE TRIGGER names_no_update BEFORE UPDATE ON names BEGIN SELECT RAISE(ABORT,'a name keeps its project'); END;
";

/// Version 2: which Mac an event came from. Beside the events and not in them, so no old row is touched and no
/// signature is over anything new. Both tables stay empty on a Mac that was never joined with another.
/// `first` marks the one Mac that everything without a row in `callers` belongs to.
const MACS: &str = "
CREATE TABLE macs (mac TEXT PRIMARY KEY, name TEXT NOT NULL, first INTEGER UNIQUE CHECK (first=1));
CREATE TABLE callers (
  event_id INTEGER UNIQUE REFERENCES events(id), name TEXT UNIQUE REFERENCES names(name),
  mac TEXT NOT NULL REFERENCES macs(mac), project TEXT, workspace TEXT, session TEXT,
  CHECK ((event_id IS NULL) <> (name IS NULL)));
CREATE TRIGGER callers_no_update BEFORE UPDATE ON callers BEGIN SELECT RAISE(ABORT,'history is append-only'); END;
CREATE TRIGGER callers_no_delete BEFORE DELETE ON callers BEGIN SELECT RAISE(ABORT,'history is append-only'); END;
CREATE TRIGGER macs_first_stays BEFORE UPDATE OF mac, first ON macs WHEN OLD.first=1
  BEGIN SELECT RAISE(ABORT,'the first Mac stays the first'); END;
CREATE TRIGGER macs_no_delete BEFORE DELETE ON macs BEGIN SELECT RAISE(ABORT,'history is append-only'); END;
";

/// What a rule says. The user signs exactly this.
#[derive(Default, Clone)]
pub struct Text {
    pub statement: String,
    pub prevents: String,
    pub stages: Vec<String>,
    pub scope: String,
}

#[derive(Default)]
pub struct Proposal {
    pub text: Text,
    pub why: String,
    /// `where` or `where | what it shows`.
    pub evidence: Vec<String>,
    pub from_post: Option<i64>,
}

pub struct Store {
    pub db: Connection,
    pub by: By,
    pub path: PathBuf,
    who: Caller,
}

/// This store is not for this program, and trying again will not help.
#[derive(Debug)]
pub struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

fn normal(s: &str) -> String {
    s.trim().to_lowercase().split_whitespace().collect::<Vec<_>>().join("-")
}

pub fn rule_id(s: &str) -> Res<i64> {
    s.trim().trim_start_matches(['R', 'r']).parse().map_err(|_| format!("`{s}` is not a rule. Use R7 or 7").into())
}

fn stage(s: &str) -> Res<String> {
    let s = normal(s);
    if STAGES.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(format!("`{s}` is not a stage. Use {}", STAGES.join(", ")).into())
    }
}

fn required(name: &str, s: &str, max: usize) -> Res<String> {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let n = s.chars().count();
    if n == 0 {
        return Err(format!("`{name}` is needed").into());
    }
    if n > max {
        return Err(format!("`{name}` is {n} characters, and the limit is {max}").into());
    }
    Ok(s)
}

fn evidence(s: &str) -> Res<Value> {
    let (place, what) = s.split_once(" | ").unwrap_or((s, ""));
    Ok(
        json!({ "where": required("evidence", place, 500)?, "what": what.trim().chars().take(MAX_TEXT).collect::<String>() }),
    )
}

/// The words that carry a statement's meaning, for spotting a rule that has been proposed before.
fn words(s: &str) -> std::collections::BTreeSet<String> {
    const COMMON: [&str; 12] =
        ["that", "with", "this", "when", "from", "must", "every", "have", "into", "same", "than", "before"];
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 3 && !COMMON.contains(w))
        .map(|w| w.trim_end_matches('s').to_string())
        .collect()
}

fn alike(a: &str, b: &str) -> bool {
    let (a, b) = (words(a), words(b));
    let small = a.len().min(b.len());
    small > 0 && a.intersection(&b).count() * 2 >= small
}

/// The Floor is reached through its own command, never through its database. It is given our environment, and with it
/// `MILLRYTE_CALLER`, so it knows the same caller.
fn floor(args: &[&str]) -> Res<Value> {
    if millryte::safe_mode() {
        return Err("safe mode: the Floor is not contacted".into());
    }
    let mut c = Command::new(std::env::var("RULEBOOK_FLOOR").unwrap_or_else(|_| "floor".into()));
    millryte::hand_the_lock_to(&mut c);
    let out = c.arg("--json").args(args).output().map_err(|e| format!("the Floor did not run: {e}"))?;
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|_| "the Floor gave no answer")?;
    match v["error"].as_str() {
        Some(e) => Err(format!("the Floor said: {e}").into()),
        None => Ok(v),
    }
}

fn connect(path: &Path, flags: OpenFlags) -> Res<Connection> {
    let db = Connection::open_with_flags(path, flags)?;
    db.busy_timeout(std::time::Duration::from_secs(10))?;
    Ok(db)
}

fn version(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("PRAGMA user_version", [], |r| r.get(0))
}

/// The version of a store, read without changing it. A connection that can write may change the file as it
/// closes. Only when a write was cut off does SQLite need one, to put back what was half written.
fn before_writing(path: &Path) -> Res<i64> {
    let read = connect(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    match version(&read) {
        Err(e) if e.sqlite_error_code() == Some(ErrorCode::ReadOnly) => {
            drop(read);
            Ok(version(&connect(path, OpenFlags::default())?)?)
        }
        found => Ok(found?),
    }
}

fn fits(found: i64) -> Result<(), Refused> {
    if found <= VERSION {
        return Ok(());
    }
    Err(Refused(format!(
        "this store is version {found}, and the rulebook {} reads up to {VERSION}. Nothing was changed. Update the rulebook.",
        env!("CARGO_PKG_VERSION")
    )))
}

impl Store {
    /// The way in for every command, tool and page. Not on a joined Mac, where nothing is made either.
    pub fn open(who: Caller) -> Res<Self> {
        // Before the store, so that a refusal does not make one.
        let who = who.or_here(millryte::has_the_records()?)?;
        let mut s = Self::usual()?;
        s.called_by(who)?;
        Ok(s)
    }

    /// Who writes from now on. For an open store it is asked again at each call, because the Mac can have been joined.
    pub fn called_by(&mut self, who: Caller) -> Res<()> {
        let who = who.or_here(millryte::has_the_records()?)?;
        if let Some(f) = &who.0 {
            self.meet(&f.mac, f.here)?;
        }
        self.who = who;
        Ok(())
    }

    fn usual() -> Res<Self> {
        let told = std::env::var_os("RULEBOOK_DB").map(PathBuf::from);
        let usual = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".rulebook/rulebook.db"));
        if millryte::safe_mode() {
            let Some(told) = told.as_ref().filter(|p| !p.as_os_str().is_empty()) else {
                return Err(Refused("safe mode: say which store with RULEBOOK_DB".into()).into());
            };
            // SQLite reads this as an address, which can name the real store in a way no check of a path sees.
            if told.as_os_str().as_encoded_bytes().starts_with(b"file:") {
                return Err(Refused("safe mode: RULEBOOK_DB must be a plain path".into()).into());
            }
            // Without a home folder it cannot be told which store is the real one.
            let Some(usual) = usual.filter(|p| p.is_absolute() && p.to_str().is_some()) else {
                return Err(Refused("safe mode: HOME does not say where the real store is".into()).into());
            };
            let folder = usual.parent().ok_or("the real store has no folder")?;
            match millryte::same_file(told, &usual) {
                // SQLite keeps files of its own beside a store, so nothing in there is anyone's copy.
                Some(false) => match millryte::is_in(told, folder) {
                    Some(false) => {}
                    Some(true) => return Err(Refused("safe mode: the real store's folder is not used".into()).into()),
                    None => return Err(Refused("safe mode: it is not clear where RULEBOOK_DB leads".into()).into()),
                },
                Some(true) => return Err(Refused("safe mode: the real store is not opened".into()).into()),
                None => return Err(Refused("safe mode: it is not clear where RULEBOOK_DB leads".into()).into()),
            }
            return Self::at(told);
        }
        Self::at(&told.or(usual).ok_or("HOME is not set")?)
    }

    pub fn at(path: &Path) -> Res<Self> {
        if path.exists() {
            fits(before_writing(path)?)?;
        } else if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(d)?;
        }
        let mut db = connect(path, OpenFlags::default())?;
        db.execute_batch("PRAGMA foreign_keys=ON;")?;
        let found = version(&db)?;
        fits(found)?;
        if found < VERSION {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let now = version(&tx)?;
            fits(now)?;
            if now < 1 {
                tx.execute_batch(SCHEMA)?;
            }
            if now < VERSION {
                tx.execute_batch(MACS)?;
                tx.execute_batch(&format!("PRAGMA user_version={VERSION};"))?;
            }
            tx.commit()?;
        }
        Ok(Self { db, by: By::Command, path: path.into(), who: Caller::default() })
    }

    /// Keeps the newest name of a Mac, and once, which one the rows without a Mac belong to: the first that was seen
    /// having the records. That one stays, also when the records move to another Mac.
    pub fn meet(&self, mac: &Mac, here: bool) -> Res<()> {
        let known = "SELECT count(*) FROM macs WHERE mac=?1 AND name=?2 AND (?3=0 OR EXISTS (SELECT 1 FROM macs WHERE first=1))";
        // Looked at first, so that reading the rules writes nothing and waits for nobody.
        if self.db.query_row(known, params![mac.id, mac.name, here], |r| r.get::<_, i64>(0))? > 0 {
            return Ok(());
        }
        self.db.execute(
            "INSERT INTO macs (mac,name) VALUES (?1,?2) ON CONFLICT(mac) DO UPDATE SET name=excluded.name",
            [&mac.id, &mac.name],
        )?;
        if here {
            self.db.execute(
                "UPDATE macs SET first=1 WHERE mac=?1 AND NOT EXISTS (SELECT 1 FROM macs WHERE first=1)",
                [&mac.id],
            )?;
        }
        Ok(())
    }

    /// What `/health` reports: the version the store has now, and how much is in it. `active` counts only
    /// rules whose signatures check out, so a program that can no longer check them shows fewer.
    pub fn health(&self) -> Res<Value> {
        // An open file can still be read after it was removed or closed to us. Not opened here: closing it
        // again would let go of SQLite's own locks.
        let name = std::ffi::CString::new(self.path.as_os_str().as_encoded_bytes())?;
        if unsafe { libc::access(name.as_ptr(), libc::R_OK) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let count = |sql: &str| self.db.query_row(sql, [], |r| r.get::<_, i64>(0));
        let active = self.all()?.iter().filter(|r| r["state"] == "active").count();
        Ok(json!({ "path": self.path.to_string_lossy(), "version": version(&self.db)?, "counts": {
            "rules": count("SELECT count(*) FROM rules")?, "events": count("SELECT count(*) FROM events")?,
            "active": active } }))
    }

    // ---- projects

    /// `bakery`, `bakery-site` and `owner/bakery-site` are one project. A name nobody has recorded
    /// is its own project, without the owner.
    pub fn project(&self, name: &str) -> Res<String> {
        let n = normal(name);
        let short = n.rsplit('/').next().unwrap_or("").to_string();
        if short.is_empty() {
            return Err("name a project, such as `bakery` or `owner/repo`".into());
        }
        for k in [&n, &short] {
            let hit = self.db.query_row("SELECT project FROM names WHERE name=?1", [k], |r| r.get(0)).optional()?;
            if let Some(p) = hit {
                return Ok(p);
            }
        }
        Ok(short)
    }

    /// Names are only ever added. Moving one would quietly change which rules an agent is given.
    pub fn name(&mut self, name: &str, project: &str) -> Res<Value> {
        let (n, p) = (normal(name), self.project(project)?);
        if n.is_empty() || n == EVERYWHERE || p == EVERYWHERE {
            return Err("give another name for a project".into());
        }
        let now = self.project(&n)?;
        if now != p && (now != n || self.has_rules(&n)?) {
            return Err(format!("`{n}` already means `{now}`").into());
        }
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.execute("INSERT OR IGNORE INTO names VALUES (?1,?2,?3)", params![n, p, self.who.name()])? > 0 {
            came_from(&tx, None, Some(&n), self.who.0.as_ref())?;
        }
        tx.commit()?;
        Ok(json!({ "message": format!("`{n}` now means the project `{p}`.") }))
    }

    fn has_rules(&self, project: &str) -> Res<bool> {
        Ok(self.all()?.iter().any(|r| r["scope"] == project))
    }

    fn scope(&self, s: &str) -> Res<String> {
        if normal(s) == EVERYWHERE {
            Ok(EVERYWHERE.into())
        } else {
            self.project(s)
        }
    }

    fn check(&self, t: &Text) -> Res<Text> {
        let mut stages = t.stages.iter().map(|s| stage(s)).collect::<Res<Vec<_>>>()?;
        stages.sort_by_key(|s| STAGES.iter().position(|x| x == s));
        stages.dedup();
        if stages.is_empty() {
            return Err(format!("say which stages it applies to: {}", STAGES.join(", ")).into());
        }
        Ok(Text {
            statement: required("statement", &t.statement, MAX_LINE)?,
            prevents: required("prevents", &t.prevents, MAX_LINE)?,
            stages,
            scope: self.scope(&t.scope)?,
        })
    }

    // ---- reading

    /// Every rule, worked out from its events. A decision without the user's signature changes
    /// nothing and is reported in `unsigned`.
    pub fn all(&self) -> Res<Vec<Value>> {
        let owner = owner::public_key(&self.db)?;
        let from = self.origins()?;
        let mut last_sig = String::new();
        let mut rules: BTreeMap<i64, Value> = BTreeMap::new();
        let mut q = self.db.prepare("SELECT id,rule_id,at,by_whom,kind,data,sig FROM events ORDER BY id")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let (id, rule, at, by): (i64, i64, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
            let (kind, raw, sig): (String, String, Option<String>) = (r.get(4)?, r.get(5)?, r.get(6)?);
            let data: Value = serde_json::from_str(&raw).unwrap_or_default();
            let v = rules.entry(rule).or_insert_with(|| {
                json!({ "id": rule, "key": format!("R{rule}"), "state": "proposed", "statement": "", "prevents": "",
                    "stages": [], "scope": "", "evidence": [], "arguments": [], "applied": [], "hindered": [],
                    "history": [], "unsigned": 0, "floor_post": null, "why": "", "proposed_by": by })
            });
            let from = from(id);
            // Left out where no Mac is known, which is everywhere on a Mac that was never joined.
            let place = |v: &mut Value, k: &str| {
                if let Some(f) = &from {
                    v[k] = f.clone();
                }
            };
            if v["history"].as_array().is_some_and(|h| h.is_empty()) {
                place(v, "proposed_from");
            }
            let decision = matches!(kind.as_str(), "activated" | "edited" | "retired");
            let mut entry = json!({ "id": id, "at": at, "by": by, "kind": kind, "data": data });
            place(&mut entry, "from");
            let counts = if decision {
                let sig = sig.unwrap_or_default();
                let payload = owner::payload(id, rule, &at, &kind, &raw, &last_sig);
                let good = owner.as_ref().is_some_and(|k| owner::signed(k, &payload, &sig));
                if good {
                    last_sig = sig;
                }
                good
            } else {
                // A rule is proposed once. A second time would change what it says without the user.
                kind != "proposed" || v["history"].as_array().is_some_and(|h| h.is_empty())
            };
            if !counts {
                v["unsigned"] = json!(v["unsigned"].as_i64().unwrap_or(0) + 1);
                entry["unsigned"] = json!(true);
                push(v, "history", entry);
                continue;
            }
            let note = |d: &Value| {
                let mut d = d.clone();
                d["at"] = json!(at);
                d["by"] = json!(by);
                place(&mut d, "from");
                d
            };
            // An agent's rewording counts only while the rule is a proposal, whatever order it arrived in.
            if matches!(kind.as_str(), "proposed" | "activated" | "edited")
                || (kind == "reworded" && v["state"] == "proposed")
            {
                for k in ["statement", "prevents", "stages", "scope"] {
                    v[k] = data[k].clone();
                }
            }
            match kind.as_str() {
                "proposed" => {
                    v["why"] = data["why"].clone();
                    v["floor_post"] = data["floor_post"].clone();
                    for e in data["evidence"].as_array().into_iter().flatten() {
                        push(v, "evidence", note(e));
                    }
                }
                "evidence" => push(v, "evidence", note(&data)),
                "argued" => push(v, "arguments", note(&data)),
                "applied" | "hindered" => push(v, &kind, note(&data)),
                "activated" => v["state"] = json!("active"),
                "retired" => v["state"] = json!("retired"),
                _ => {}
            }
            // Recorded use does not change what the user is reading, so it does not make the page stale.
            if !matches!(kind.as_str(), "applied" | "hindered") {
                v["last_event"] = json!(id);
            }
            push(v, "history", entry);
        }
        Ok(rules.into_values().collect())
    }

    /// For each event, the Mac it came from, by its newest name, and the session as it was told.
    fn origins(&self) -> Res<impl Fn(i64) -> Option<Value>> {
        let mut q = self.db.prepare("SELECT mac,name,first FROM macs")?;
        let mut first = None;
        let mut names = BTreeMap::new();
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let (mac, name): (String, String) = (r.get(0)?, r.get(1)?);
            if r.get::<_, Option<i64>>(2)?.is_some() {
                first = Some(json!({ "mac": name, "mac_id": mac }));
            }
            names.insert(mac, name);
        }
        let sql = "SELECT event_id,mac,project,workspace,session FROM callers WHERE event_id IS NOT NULL";
        let mut q = self.db.prepare(sql)?;
        let mut rows = q.query([])?;
        let mut told = BTreeMap::new();
        while let Some(r) = rows.next()? {
            let mac: String = r.get(1)?;
            let t = |i| r.get::<_, Option<String>>(i);
            let v = json!({ "mac": names.get(&mac), "mac_id": mac, "project": t(2)?, "workspace": t(3)?, "session": t(4)? });
            told.insert(r.get::<_, i64>(0)?, v);
        }
        Ok(move |event: i64| told.get(&event).or(first.as_ref()).cloned())
    }

    /// The Mac that the rows without one belong to.
    pub fn first_mac(&self) -> Res<Option<String>> {
        Ok(self.db.query_row("SELECT mac FROM macs WHERE first=1", [], |r| r.get(0)).optional()?)
    }

    pub fn rule(&self, id: i64) -> Res<Value> {
        self.all()?.into_iter().find(|r| r["id"] == id).ok_or_else(|| format!("there is no rule R{id}").into())
    }

    /// The one call an agent makes before it starts: what is in force, for this project and stage.
    pub fn read(&self, project: &str, for_stage: &str, with_proposed: bool) -> Res<Value> {
        let (project, st) = (self.project(project)?, stage(for_stage)?);
        let all = self.all()?;
        let known = all.iter().any(|r| r["scope"] == project.as_str())
            || self.db.query_row("SELECT count(*) FROM names WHERE project=?1", [&project], |r| r.get::<_, i64>(0))?
                > 0;
        let fits = |r: &&Value| {
            (r["scope"] == EVERYWHERE || r["scope"] == project.as_str())
                && r["stages"].as_array().is_some_and(|s| s.iter().any(|x| x == st.as_str()))
        };
        let brief = |r: &Value| {
            json!({ "id": r["id"], "key": r["key"], "statement": r["statement"], "prevents": r["prevents"],
                "scope": r["scope"], "stages": r["stages"], "state": r["state"] })
        };
        let pick = |state: &str| all.iter().filter(fits).filter(|r| r["state"] == state).map(brief).collect::<Vec<_>>();
        let (active, proposed) = (pick("active"), pick("proposed"));
        let unsigned: Vec<&Value> =
            all.iter().filter(|r| r["unsigned"].as_i64() > Some(0)).map(|r| &r["key"]).collect();
        let waiting = proposed.len();
        Ok(json!({ "read": true, "project": project, "stage": st, "known_project": known, "rules": active,
            "waiting": waiting, "proposed": if with_proposed { json!(proposed) } else { Value::Null },
            "unsigned": unsigned }))
    }

    /// With a project: its own rules, and the ones for everywhere.
    pub fn list(&self, state: Option<&str>, project: Option<&str>) -> Res<Value> {
        let project = project.map(|p| self.project(p)).transpose()?;
        let mut rules = self.all()?;
        rules.retain(|r| {
            state.is_none_or(|s| r["state"] == s)
                && project.as_ref().is_none_or(|p| r["scope"] == EVERYWHERE || r["scope"] == p.as_str())
        });
        Ok(json!({ "list": rules }))
    }

    // ---- what agents do

    fn add(&mut self, rule: Option<i64>, kind: &str, data: Value) -> Res<i64> {
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = match rule {
            Some(id) => id,
            None => {
                tx.execute("INSERT INTO rules DEFAULT VALUES", [])?;
                tx.last_insert_rowid()
            }
        };
        tx.execute(
            "INSERT INTO events (rule_id,at,by_whom,kind,data) VALUES (?1,datetime('now'),?2,?3,?4)",
            params![id, self.who.name(), kind, data.to_string()],
        )?;
        came_from(&tx, Some(tx.last_insert_rowid()), None, self.who.0.as_ref())?;
        tx.commit()?;
        Ok(id)
    }

    pub fn propose(&mut self, p: &Proposal) -> Res<Value> {
        let t = self.check(&p.text)?;
        let mut found = p.evidence.iter().map(|e| evidence(e)).collect::<Res<Vec<_>>>()?;
        if let Some(post) = p.from_post {
            let v = floor(&["read", &post.to_string()])?;
            let e = v["entries"].as_array().and_then(|a| a.iter().find(|e| e["id"] == post).cloned());
            let e = e.ok_or_else(|| format!("the Floor has no post #{post}"))?;
            let text = |k: &str| e[k].as_str().unwrap_or("").to_string();
            let body: String = text("body").chars().take(MAX_TEXT).collect();
            found.insert(
                0,
                json!({ "where": format!("Floor #{post}, {}/{}", text("project"), text("area")), "what": body }),
            );
        }
        if found.is_empty() {
            return Err("a proposal needs evidence: where it went wrong, such as a pull request or a Floor post".into());
        }
        let all = self.all()?;
        if let Some(r) = p.from_post.and_then(|post| all.iter().find(|r| r["floor_post"] == post)) {
            return Err(
                format!("Floor #{} is already {}", p.from_post.unwrap_or(0), r["key"].as_str().unwrap_or("")).into()
            );
        }
        let like: Vec<Value> = all
            .iter()
            .filter(|r| alike(r["statement"].as_str().unwrap_or(""), &t.statement))
            .map(|r| {
                let why = r["history"].as_array().into_iter().flatten().rfind(|h| h["kind"] == "retired");
                json!({ "key": r["key"], "state": r["state"], "statement": r["statement"],
                    "why_retired": why.map(|h| h["data"]["why"].clone()) })
            })
            .collect();
        let why: String = p.why.trim().chars().take(MAX_TEXT).collect();
        let data = json!({ "statement": t.statement, "prevents": t.prevents, "stages": t.stages, "scope": t.scope,
            "why": why, "evidence": found, "floor_post": p.from_post });
        let id = self.add(None, "proposed", data)?;
        let mut message = format!("Proposed as R{id}. It is not in force until the user makes it active.");
        if let Some(post) = p.from_post {
            let text = format!("Proposed as rule R{id}: {} Add your evidence to R{id} in the rulebook, or argue against it there. The user decides.", t.statement);
            match floor(&["reply", &post.to_string(), &text]) {
                Ok(_) => message += &format!(" Floor #{post} now links to it."),
                Err(e) => {
                    let mut why = e.to_string();
                    // The Floor was asked through its command, so its refusal names that one.
                    if self.by == By::Tool && why.starts_with("the Floor said: not on the Floor yet") {
                        why = "this session has not joined the Floor. Call `floor_join`, then answer there with \
                               `floor_reply`"
                            .into();
                    }
                    message += &format!(" It links to Floor #{post}, but no reply was posted there: {why}.")
                }
            }
        }
        Ok(json!({ "message": message, "id": id, "similar": like }))
    }

    pub fn reword(&mut self, id: i64, t: &Text) -> Res<Value> {
        let r = self.rule(id)?;
        if r["state"] != "proposed" {
            return Err(format!(
                "R{id} is {}. Only the user changes it, on the page. Say what is wrong with {}",
                r["state"].as_str().unwrap_or(""),
                if self.by == By::Tool { "`rulebook_argue`".into() } else { format!("`rulebook argue R{id}`") }
            )
            .into());
        }
        let old = |new: &str, k: &str| {
            if new.trim().is_empty() {
                r[k].as_str().unwrap_or("").to_string()
            } else {
                new.to_string()
            }
        };
        let stages = if t.stages.is_empty() {
            r["stages"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_string)).collect()
        } else {
            t.stages.clone()
        };
        let t = self.check(&Text {
            statement: old(&t.statement, "statement"),
            prevents: old(&t.prevents, "prevents"),
            stages,
            scope: old(&t.scope, "scope"),
        })?;
        let data = json!({ "statement": t.statement, "prevents": t.prevents, "stages": t.stages, "scope": t.scope });
        self.add(Some(id), "reworded", data)?;
        Ok(json!({ "message": format!("R{id} reworded. The old wording is in its history.") }))
    }

    pub fn add_evidence(&mut self, id: i64, text: &str) -> Res<Value> {
        self.rule(id)?;
        self.add(Some(id), "evidence", evidence(text)?)?;
        Ok(json!({ "message": format!("Evidence added to R{id}.") }))
    }

    pub fn argue(&mut self, id: i64, text: &str) -> Res<Value> {
        self.rule(id)?;
        self.add(Some(id), "argued", json!({ "text": required("text", text, MAX_TEXT)? }))?;
        Ok(json!({ "message": format!("Your argument is on R{id}, where the user decides.") }))
    }

    /// `applied`: it changed what was done. `hindered`: it got in the way.
    pub fn used(&mut self, id: i64, helped: bool, on: &str, note: &str) -> Res<Value> {
        let r = self.rule(id)?;
        if r["state"] != "active" {
            return Err(format!("R{id} is {}, so it is not in force", r["state"].as_str().unwrap_or("")).into());
        }
        let data = json!({ "on": required("on", on, 300)?, "note": required("note", note, 1000)? });
        self.add(Some(id), if helped { "applied" } else { "hindered" }, data)?;
        Ok(
            json!({ "message": format!("Recorded on R{id}. Thank you: this is how the user learns which rules earn their place.") }),
        )
    }

    // ---- what only the user does

    /// `seen` is the last event the page showed, so nobody signs a wording they have not read.
    /// `from`: the Mac whose page it was, if one is known. The server has made sure that it may.
    #[allow(clippy::too_many_arguments)]
    pub fn decide(
        &mut self,
        owner: &Owner,
        from: Option<&From>,
        id: i64,
        action: &str,
        t: &Text,
        why: &str,
        seen: i64,
    ) -> Res<Value> {
        let r = self.rule(id)?;
        let state = r["state"].as_str().unwrap_or("").to_string();
        if r["last_event"] != seen {
            return Err("this rule changed while you were reading it. The page has the new version now".into());
        }
        if let Some(f) = from {
            self.meet(&f.mac, f.here)?;
        }
        let why: String = why.trim().chars().take(MAX_TEXT).collect();
        let (kind, data) = match (action, state.as_str()) {
            ("activate", "proposed" | "retired") | ("edit", "active") => {
                let t = self.check(t)?;
                self.room(id, &t)?;
                let d = json!({ "statement": t.statement, "prevents": t.prevents, "stages": t.stages, "scope": t.scope, "why": why });
                (if action == "edit" { "edited" } else { "activated" }, d)
            }
            ("retire", "proposed" | "active") => {
                if why.is_empty() {
                    return Err("say why, so it is not proposed again".into());
                }
                ("retired", json!({ "why": why }))
            }
            _ => return Err(format!("a rule that is {state} cannot be changed that way").into()),
        };
        // The chain needs the last good signature, and nothing may slip in between.
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Signed with a key that is no longer the stored one, it would be recorded and then ignored.
        if !owner.is_stored(&tx)? {
            return Err("your passphrase was cleared or replaced after you unlocked. Reload the page".into());
        }
        let now: i64 = tx.query_row("SELECT max(id) FROM events WHERE rule_id=?1", [id], |r| r.get(0))?;
        if now != r["history"].as_array().and_then(|h| h.last()).and_then(|h| h["id"].as_i64()).unwrap_or(0) {
            return Err("this rule changed while you were reading it. The page has the new version now".into());
        }
        let next: i64 = tx.query_row("SELECT COALESCE(max(id),0)+1 FROM events", [], |r| r.get(0))?;
        let at: String = tx.query_row("SELECT datetime('now')", [], |r| r.get(0))?;
        let raw = data.to_string();
        let sig = owner.sign(&owner::payload(next, id, &at, kind, &raw, &owner::last_signature(&tx)?));
        tx.execute(
            "INSERT INTO events (id,rule_id,at,by_whom,kind,data,sig) VALUES (?1,?2,?3,'the user',?4,?5,?6)",
            params![next, id, at, kind, raw, sig],
        )?;
        came_from(&tx, Some(next), None, from)?;
        tx.commit()?;
        Ok(json!({ "message": format!("R{id} {kind}.") }))
    }

    /// Refuses the rule that would make some project's list too long to read every time.
    fn room(&self, id: i64, t: &Text) -> Res<()> {
        let active: Vec<Value> = self.all()?.into_iter().filter(|r| r["state"] == "active" && r["id"] != id).collect();
        let mut projects: Vec<&str> = active.iter().filter_map(|r| r["scope"].as_str()).collect();
        projects.push(EVERYWHERE);
        if t.scope != EVERYWHERE {
            projects = vec![&t.scope];
        }
        for s in &t.stages {
            for p in &projects {
                let n = active
                    .iter()
                    .filter(|r| r["scope"] == EVERYWHERE || r["scope"] == *p)
                    .filter(|r| r["stages"].as_array().is_some_and(|x| x.iter().any(|y| y == s.as_str())))
                    .count();
                if n >= MAX_ACTIVE {
                    return Err(format!("{p} already has {MAX_ACTIVE} active rules for {s}. Retire one first").into());
                }
            }
        }
        Ok(())
    }
}

/// Notes where an event or a name came from, in the same step as the event itself.
fn came_from(tx: &Connection, event: Option<i64>, name: Option<&str>, from: Option<&From>) -> Res<()> {
    if let Some(f) = from {
        tx.execute(
            "INSERT INTO callers (event_id,name,mac,project,workspace,session) VALUES (?1,?2,?3,?4,?5,?6)",
            params![event, name, f.mac.id, f.project, f.workspace, f.session],
        )?;
    }
    Ok(())
}

fn push(v: &mut Value, key: &str, item: Value) {
    if let Some(a) = v[key].as_array_mut() {
        a.push(item);
    }
}
