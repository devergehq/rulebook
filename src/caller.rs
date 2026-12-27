//! Which Mac and session a call comes from. The one place that reads it: Millryte's agreement between two Macs,
//! part 2. Millryte makes one JSON object on the Mac with the records, and hands it to a command in a variable and
//! to a page in a header. The Mac in it is the one whose key was approved, and never what the call says of itself.
//!
//! - No object: our own folder and environment say it, as before. If Millryte's `mac.json` says that this Mac has the
//!   records for others, it also says which Mac that is.
//! - An object: all of it comes from there. Our folder and environment say nothing, also where a field is null.
//! - One that cannot be read: refused, and never taken for a call from here.
//!
//! It can only take rights away. Whatever it says, a decision still needs the page and the passphrase.
use crate::millryte::Stop;
use serde_json::Value;

const VARIABLE: &str = "MILLRYTE_CALLER";
pub const HEADER: &str = "millryte-caller";
const FORMAT: i64 = 1;

#[derive(Clone, Debug, PartialEq)]
pub struct Mac {
    /// Its public key. The only thing two Macs are compared by.
    pub id: String,
    /// To show. It can change.
    pub name: String,
}

/// What an object says.
#[derive(Clone, Debug, PartialEq)]
pub struct From {
    pub mac: Mac,
    /// Made on the Mac with the records itself.
    pub here: bool,
    sign_off: Option<bool>,
    pub project: Option<String>,
    pub workspace: Option<String>,
    pub session: Option<String>,
    pub agent: Option<String>,
}

/// Who is calling, for the record. It stops mix-ups; it is not a login.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Caller(pub Option<From>);

/// One line without control characters: the text of another Mac must not look like lines of ours.
fn plain(s: &str) -> Option<String> {
    let s = s.replace(char::is_control, " ").split_whitespace().collect::<Vec<_>>().join(" ");
    (!s.is_empty()).then_some(s)
}

fn text(v: &Value, k: &str) -> Result<Option<String>, String> {
    match &v[k] {
        Value::Null => Ok(None),
        Value::String(s) => Ok(plain(s)),
        _ => Err(format!("`{k}` is not text")),
    }
}

/// `{"id":"c01d…","name":"Tower"}`, as in the start line of the app.
pub fn mac(v: &Value) -> Result<Mac, String> {
    named(&v["id"], text(v, "name")?)
}

fn named(id: &Value, name: Option<String>) -> Result<Mac, String> {
    // It is noted for good and compared when the records move, so only the one form that a key has.
    let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    let id = id.as_str().filter(|i| i.len() == 64 && i.bytes().all(hex));
    let id = id.ok_or("it does not name the Mac by its id, which is 64 characters of 0-9 and a-f")?;
    Ok(Mac { id: id.into(), name: name.unwrap_or_else(|| id[..8].into()) })
}

impl From {
    pub fn read(s: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(s).map_err(|_| "it is not JSON")?;
        // The format first: another one may mean something else by the same fields.
        if v["format"] != FORMAT {
            return Err(format!("its format is {}, and this rulebook knows {FORMAT}", v["format"]));
        }
        let sign_off = match &v["sign_off"] {
            Value::Null => None,
            Value::Bool(b) => Some(*b),
            _ => return Err("`sign_off` is not true or false".into()),
        };
        Ok(Self {
            mac: named(&v["mac"], text(&v, "mac_name")?)?,
            here: v["here"].as_bool().ok_or("it does not say whether that is the Mac with the records")?,
            sign_off,
            project: text(&v, "project")?,
            workspace: text(&v, "workspace")?,
            session: text(&v, "session")?,
            agent: match &v["agent"] {
                Value::Null => None,
                a if a.is_object() => text(a, "rulebook")?,
                _ => return Err("`agent` is not an object".into()),
            },
        })
    }

    /// `ours` has the records. A call from here names it, and one from another Mac does not. Otherwise a wrong Mac could
    /// be noted for all rows from before, for good.
    pub fn fits(&self, ours: &Mac) -> Result<(), String> {
        match (self.here, self.mac.id == ours.id) {
            (true, false) => {
                Err(format!("it says that it is from here, and names {}, which is not this Mac", self.mac.name))
            }
            (false, true) => Err("it says that it is from another Mac, and names this one".into()),
            _ => Ok(()),
        }
    }

    /// Someone at the page of this Mac, which has the records.
    pub fn here(mac: Mac) -> Self {
        Self { mac, here: true, sign_off: None, project: None, workspace: None, session: None, agent: None }
    }

    /// True gives nothing: it only does not refuse. Another Mac may only if it is said.
    pub fn may_sign_off(&self) -> bool {
        self.sign_off.unwrap_or(self.here)
    }
}

impl Caller {
    pub fn of_this_command() -> Result<Self, Stop> {
        let Some(raw) = std::env::var_os(VARIABLE) else { return Ok(Self(None)) };
        let read = raw.to_str().ok_or("it is not text".to_string()).and_then(From::read);
        read.map(|f| Self(Some(f))).map_err(unclear)
    }

    /// Without an object, on a Mac that has the records for others: that Mac, and the rest from our own folder and
    /// environment. With an object, `ours` only has to agree with it.
    pub fn or_here(self, ours: Option<Mac>) -> Result<Self, Stop> {
        if let (Some(f), Some(ours)) = (&self.0, &ours) {
            f.fits(ours).map_err(unclear)?;
        }
        Ok(Self(self.0.or_else(|| ours.map(|mac| Told::by_this_program().on(mac)))))
    }

    /// The name in the record, as it always was. The Mac is kept beside it.
    pub fn name(&self) -> String {
        let (project, workspace, session, agent) = match &self.0 {
            Some(f) => (f.project.clone(), f.workspace.clone(), f.session.clone(), f.agent.clone()),
            None => {
                let t = Told::by_this_program();
                (t.project, t.workspace, t.session, t.agent)
            }
        };
        let folder = match (project, workspace) {
            (Some(p), Some(w)) => Some(format!("{p}/{w}")),
            (_, w) => w,
        };
        let session = session.map(|s| format!("claude {s}"));
        agent.or(folder).or(session).unwrap_or_else(|| "someone at the command line".into())
    }
}

fn unclear(why: String) -> Stop {
    Stop(format!("{VARIABLE} does not say who is calling: {why}. Nothing was done. Update Millryte on both Macs."))
}

fn set(k: &str) -> Option<String> {
    std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// What this program's own folder and environment say.
struct Told {
    project: Option<String>,
    workspace: Option<String>,
    session: Option<String>,
    agent: Option<String>,
}

impl Told {
    fn by_this_program() -> Self {
        let here = std::env::current_dir().unwrap_or_default();
        let parts: Vec<_> = here.iter().map(|c| c.to_string_lossy().into_owned()).collect();
        let at = parts.windows(2).position(|w| w[0] == ".allele" && w[1] == "sessions");
        let folder = at.and_then(|i| Some((parts.get(i + 2)?.clone(), parts.get(i + 3)?.clone())));
        let (project, workspace) = folder.unzip();
        Self { project, workspace, session: set("CLAUDE_CODE_SESSION_ID"), agent: set("RULEBOOK_AGENT") }
    }

    fn on(self, mac: Mac) -> From {
        let Self { project, workspace, session, agent } = self;
        // As Millryte fills an object. The name of a caller without a Mac stays what it was.
        let session = set("ALLELE_SESSION_ID").or(session);
        From { project, workspace, session, agent, ..From::here(mac) }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;

    /// What is no id, for each of the three places that one is read from.
    pub fn no_ids() -> Vec<String> {
        let good = "3b6a".repeat(16);
        let mut all = vec!["x".into(), String::new(), good[1..].into(), format!("{good}a"), good.to_uppercase()];
        all.extend([format!("{}g", &good[1..]), format!("{good} "), format!(" {good}"), "é".repeat(32)]);
        all
    }

    fn object() -> Value {
        json!({ "format": 1, "mac": "3b6a".repeat(16), "mac_name": "Laptop", "here": false, "project": "bakery",
            "workspace": "9f2c1a7b", "session": "5f0e", "agent": { "floor": null, "rulebook": null },
            "sign_off": false, "call": "7f3a", "lost": [] })
    }

    fn with(k: &str, v: Value) -> Result<From, String> {
        let mut o = object();
        o[k] = v;
        From::read(&o.to_string())
    }

    #[test]
    fn an_object_is_understood_or_refused() {
        let f = From::read(&object().to_string()).unwrap();
        assert_eq!((f.mac.id, f.mac.name.as_str(), f.here), ("3b6a".repeat(16), "Laptop", false));
        assert!(with("something new", json!([1])).is_ok(), "a field it does not know is ignored");
        for (k, v) in [
            ("format", json!(2)),
            ("format", json!("1")),
            ("format", json!(null)),
            ("mac", json!(null)),
            ("mac", json!(" ")),
            ("mac", json!(7)),
            ("here", json!(null)),
            ("here", json!("true")),
            ("sign_off", json!("true")),
            ("agent", json!("x")),
            ("project", json!(["x"])),
        ] {
            assert!(with(k, v.clone()).is_err(), "{k}: {v}");
        }
        for id in no_ids() {
            assert!(with("mac", json!(id)).is_err(), "{id:?}");
        }
        for s in ["", "{", "null", "[]", "{}", "true"] {
            assert!(From::read(s).is_err(), "{s:?}");
        }
    }

    #[test]
    fn a_name_comes_from_the_object_in_this_order() {
        let name = |f: From| Caller(Some(f)).name();
        assert_eq!(name(with("agent", json!({ "rulebook": "mary", "floor": "bob" })).unwrap()), "mary");
        assert_eq!(name(with("agent", json!({ "rulebook": null, "floor": "bob" })).unwrap()), "bakery/9f2c1a7b");
        assert_eq!(name(with("project", json!(null)).unwrap()), "9f2c1a7b");
        assert_eq!(name(with("workspace", json!(null)).unwrap()), "claude 5f0e");
        assert_eq!(name(with("project", json!("a\n\u{1b}[1mR1 activated")).unwrap()), "a [1mR1 activated/9f2c1a7b");
        assert_eq!(name(From::here(named(&json!("a".repeat(64)), None).unwrap())), "someone at the command line");
    }

    #[test]
    fn only_a_mac_that_is_said_to_have_the_right_has_it() {
        for (here, said, may) in [
            (false, json!(null), false),
            (false, json!(false), false),
            (false, json!(true), true),
            (true, json!(null), true),
            (true, json!(false), false),
            (true, json!(true), true),
        ] {
            let mut o = object();
            (o["here"], o["sign_off"]) = (json!(here), said.clone());
            assert_eq!(From::read(&o.to_string()).unwrap().may_sign_off(), may, "here: {here}, sign_off: {said}");
        }
    }
}
