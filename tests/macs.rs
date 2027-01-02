//! The agreement between two Macs, for the lines that bind the rulebook. Millryte is played here: a small stand-in made
//! from the agreement's own examples writes `mac.json`, and hands over the caller as it is written there. It cannot
//! show that the real one builds the same object, or that the Mac in it comes from the key.
mod common;
use common::{post, Book, Page, BACK, PASS};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

const TOWER: &str = "c01d000000000000000000000000000000000000000000000000000000000000";
const LAPTOP: &str = "3b6a000000000000000000000000000000000000000000000000000000000000";

/// The example of part 2.
fn laptop() -> Value {
    json!({"format":1,"mac":LAPTOP,"mac_name":"Laptop","here":false,"project":"bakery","workspace":"9f2c1a7b",
        "session":"5f0e1d2c-0000-4000-8000-000000000001","agent":{"floor":null,"rulebook":null},"sign_off":false,
        "call":"7f3a9c0e5b1d4e2f8a6b0c9d1e2f3a4b","lost":[]})
}

/// The same for a call on the Mac with the records, by the same names of folders.
fn tower() -> Value {
    with(laptop(), json!({ "mac": TOWER, "mac_name": "Tower", "here": true, "sign_off": true, "call": null }))
}

fn with(mut v: Value, more: Value) -> Value {
    for (k, x) in more.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

/// The examples of "What each Mac knows about itself".
fn role(b: &Book, role: &str) {
    let v = match role {
        "records" => {
            json!({"format":1,"role":"records","id":TOWER,"name":"Tower","macs":[{"id":LAPTOP,"name":"Laptop","sign_off":false}]})
        }
        _ => {
            json!({"format":1,"role":role,"id":LAPTOP,"name":"Laptop","records":{"id":TOWER,"name":"Tower"},"macs":[]})
        }
    };
    write_role(b, &v.to_string());
}

fn write_role(b: &Book, text: &str) {
    std::fs::create_dir_all(b.0.path().join(".millryte")).unwrap();
    std::fs::write(b.0.path().join(".millryte/mac.json"), text).unwrap();
}

/// A command as Millryte starts it. The folder and the environment are of somebody else, to see that they do not count.
fn cmd(b: &Book, caller: Option<&str>) -> Command {
    let folder = b.0.path().join(".allele/sessions/wrong/folder");
    std::fs::create_dir_all(&folder).unwrap();
    let mut c = b.cmd();
    c.current_dir(folder).env("RULEBOOK_AGENT", "wrong-agent").env("CLAUDE_CODE_SESSION_ID", "wrong-session");
    caller.map(|o| c.env("MILLRYTE_CALLER", o));
    c
}

fn run(b: &Book, caller: Option<&str>, args: &[&str]) -> (i32, String) {
    let mut c = cmd(b, caller).args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    // A page that should have been refused would run for ever. Long, because macOS can take many seconds to look at a
    // program or script before its first run.
    let start = std::time::Instant::now();
    while c.try_wait().unwrap().is_none() {
        if start.elapsed().as_secs() >= 60 {
            c.kill().unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let o = c.wait_with_output().unwrap();
    (o.status.code().unwrap_or(-1), String::from_utf8([o.stdout, o.stderr].concat()).unwrap())
}

fn ok(b: &Book, caller: &Value, args: &[&str]) -> String {
    let (code, said) = run(b, Some(&caller.to_string()), args);
    assert_eq!(code, 0, "{args:?}: {said}");
    said
}

const PROPOSE: [&str; 11] = [
    "propose",
    "--statement",
    "One",
    "--prevents",
    "p",
    "--stages",
    "build",
    "--scope",
    "everywhere",
    "--evidence",
    "o/r#1 | it broke",
];

/// Every command that needs the store, with one that writes for each way of writing.
const COMMANDS: [&[&str]; 12] = [
    &["for", "bakery", "build"],
    &["list"],
    &["show", "R1"],
    &PROPOSE,
    &["reword", "R1", "--statement", "Uno"],
    &["evidence", "R1", "e"],
    &["argue", "R1", "a"],
    &["applied", "R1", "--on", "x", "--note", "y"],
    &["hindered", "R1", "--on", "x", "--note", "y"],
    &["name", "x", "bakery"],
    &["serve", "--port", "0"],
    &["serve", "--port", "0", "--hostname", "a.local"],
];

/// All rows of the tables that store 1 has.
fn rows(db: &Path) -> Vec<String> {
    rows_of(db, &["rules", "events", "names", "owner"])
}

fn rows_of(db: &Path, tables: &[&str]) -> Vec<String> {
    let c = rusqlite::Connection::open(db).unwrap();
    let mut all = Vec::new();
    for t in tables {
        let mut q = c.prepare(&format!("SELECT * FROM {t}")).unwrap();
        let n = q.column_count();
        let cell = |v: rusqlite::types::ValueRef| match v.as_str() {
            Ok(text) => format!("{text:?} "),
            _ => format!("{v:?} "),
        };
        let row = |r: &rusqlite::Row| Ok((0..n).map(|i| cell(r.get_ref(i).unwrap())).collect::<String>());
        all.extend(q.query_map([], row).unwrap().map(|r| format!("{t}: {}", r.unwrap())));
    }
    all
}

fn count(b: &Book, sql: &str) -> i64 {
    rusqlite::Connection::open(b.db()).unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
}

/// A request as Millryte passes it on, with the header.
fn asked(p: &Page, method: &str, path: &str, header: &str, body: &Value) -> (u16, String) {
    let host = format!("127.0.0.1:{}", p.1);
    let plain = match method {
        "GET" => format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n"),
        _ => post(path, &host, &format!("http://{host}"), &body.to_string()),
    };
    p.raw(&plain.replacen("\r\n", &format!("\r\n{header}"), 1))
}

fn header(v: &Value) -> String {
    format!("Millryte-Caller: {v}\r\n")
}

fn decision(b: &Book, token: &str, action: &str) -> Value {
    let r = b.show(1);
    json!({ "token": token, "id": 1, "action": action, "seen": r["last_event"], "why": "because",
        "statement": r["statement"], "prevents": r["prevents"], "stages": r["stages"], "scope": r["scope"] })
}

fn token(body: &str) -> String {
    serde_json::from_str::<Value>(body).unwrap()["token"].as_str().unwrap().to_string()
}

// ---- who made it

#[test]
fn a_use_a_proposal_and_an_argument_show_the_session_and_the_mac() {
    let b = Book::new();
    role(&b, "records");
    let p = b.serve();
    let t = p.choose();
    ok(&b, &laptop(), &PROPOSE);
    ok(&b, &laptop(), &["argue", "R1", "too wide"]);
    ok(&b, &tower(), &["argue", "R1", "not at all"]);
    ok(&b, &laptop(), &["evidence", "R1", "o/r#2"]);
    assert_eq!(p.decide(&b, &t, 1, "activate", json!({})).0, 200);
    ok(&b, &laptop(), &["applied", "R1", "--on", "o/r#3", "--note", "found it"]);
    ok(&b, &tower(), &["hindered", "R1", "--on", "o/r#4", "--note", "slow"]);
    ok(&b, &laptop(), &["name", "bakery-site", "bakery"]);

    let said = ok(&b, &tower(), &["show", "R1"]);
    for line in [
        "- bakery/9f2c1a7b on Laptop: too wide",
        "- bakery/9f2c1a7b on Tower: not at all",
        "- o/r#3: found it (bakery/9f2c1a7b on Laptop)",
        "- o/r#4: slow (bakery/9f2c1a7b on Tower)",
        "proposed by bakery/9f2c1a7b on Laptop",
        "evidence by bakery/9f2c1a7b on Laptop",
        "activated by the user on Tower",
    ] {
        assert!(said.contains(line), "{line:?} is missing: {said}");
    }
    assert!(!said.contains("wrong"), "the folder and the environment say nothing: {said}");
    let r = b.show(1);
    let from = json!({ "mac": "Laptop", "mac_id": LAPTOP, "project": "bakery", "workspace": "9f2c1a7b",
        "session": "5f0e1d2c-0000-4000-8000-000000000001" });
    assert_eq!((&r["proposed_from"], &r["applied"][0]["from"]), (&from, &from));
    assert_eq!(r["hindered"][0]["from"]["mac_id"], TOWER, "the same folders, and another agent");
    assert_eq!(count(&b, &format!("SELECT count(*) FROM callers WHERE name='bakery-site' AND mac='{LAPTOP}'")), 1);

    // The Mac got another name. The page shows it as well.
    ok(&b, &with(laptop(), json!({ "mac_name": "Büro" })), &["list"]);
    assert_eq!(b.show(1)["proposed_from"]["mac"], "Büro");
    assert!(p.get("/rules").1.contains(r#""mac":"Büro""#));
}

#[test]
fn what_the_object_leaves_out_is_not_looked_for_here() {
    let b = Book::new();
    role(&b, "records");
    let none = json!({ "project": null, "workspace": null, "session": null });
    ok(&b, &with(laptop(), none), &PROPOSE);
    let r = b.show(1);
    assert_eq!(r["proposed_by"], "someone at the command line");
    assert_eq!((&r["proposed_from"]["mac"], &r["proposed_from"]["session"]), (&json!("Laptop"), &json!(null)));
    let mary = with(laptop(), json!({ "agent": { "floor": "bob", "rulebook": "mary" } }));
    ok(&b, &mary, &["argue", "R1", "x"]);
    assert_eq!(b.show(1)["arguments"][0]["by"], "mary", "its own field, and not the Floor's");
}

/// Agreement, addition A1.
#[test]
fn without_an_object_the_mac_with_the_records_says_which_it_is() {
    let b = Book::new();
    let (code, _) = run(&b, None, &PROPOSE);
    assert_eq!(code, 0);
    assert!(b.show(1).get("proposed_from").is_none(), "never joined: no Mac");
    assert_eq!(count(&b, "SELECT (SELECT count(*) FROM macs)+(SELECT count(*) FROM callers)"), 0);

    // The first call after joining is one that needs no store at all.
    role(&b, "records");
    assert_eq!(run(&b, None, &["guide"]).0, 0);
    assert_eq!(count(&b, &format!("SELECT count(*) FROM macs WHERE first=1 AND mac='{TOWER}'")), 1);
    assert!(cmd(&b, None).env("ALLELE_SESSION_ID", "allele-1").args(["argue", "R1", "x"]).status().unwrap().success());
    let r = b.show(1);
    assert_eq!(r["arguments"][0]["from"]["session"], "allele-1");
    assert_eq!(r["proposed_from"], json!({ "mac": "Tower", "mac_id": TOWER }), "a row from before");
    let a = &r["arguments"][0];
    assert_eq!((&a["by"], &a["from"]["workspace"]), (&json!("wrong-agent"), &json!("folder")), "our own folder");
    assert_eq!(a["from"]["mac_id"], TOWER);

    // The records move. Old rows stay with the first Mac, and new ones are of the new one.
    write_role(
        &b,
        &format!(r#"{{"format":1,"role":"records","id":"{}","name":"Studio","macs":[]}}"#, "b0b0".repeat(16)),
    );
    run(&b, None, &["argue", "R1", "y"]);
    let r = b.show(1);
    assert_eq!((&r["proposed_from"]["mac"], &r["arguments"][0]["from"]["mac"]), (&json!("Tower"), &json!("Tower")));
    assert_eq!(r["arguments"][1]["from"]["mac"], "Studio");
    let steal = "UPDATE macs SET first=NULL WHERE first=1";
    assert!(
        b.sql(steal).is_err()
            && b.sql("PRAGMA foreign_keys=OFF; DELETE FROM macs").is_err()
            && b.sql("DELETE FROM callers").is_err()
            && b.sql("UPDATE callers SET mac='x'").is_err()
    );
}

#[test]
fn an_event_is_not_kept_without_the_mac_it_came_from() {
    let b = Book::new();
    role(&b, "records");
    ok(&b, &laptop(), &PROPOSE);
    let p = b.serve();
    let t = p.choose();
    b.sql("CREATE TRIGGER broken BEFORE INSERT ON callers BEGIN SELECT RAISE(ABORT,'broken on purpose'); END").unwrap();
    let had = rows(&b.db());
    for args in [&["argue", "R1", "x"][..], &PROPOSE, &["reword", "R1", "--statement", "Uno"], &["name", "x", "bakery"]]
    {
        let (code, said) = run(&b, Some(&laptop().to_string()), args);
        assert!(code == 1 && said.contains("broken on purpose"), "{args:?}: {code} {said}");
    }
    let (code, said) = p.post("/decide", decision(&b, &t, "activate"));
    assert!(code != 200 && said.contains("broken on purpose"), "{code} {said}");
    assert_eq!(rows(&b.db()), had);
}

// ---- refused, and never taken for a call from here

fn unreadable() -> Vec<String> {
    let bad = |more: Value| with(laptop(), more).to_string();
    vec![
        String::new(),
        "{".into(),
        "null".into(),
        "{}".into(),
        bad(json!({ "format": 2 })),
        bad(json!({ "format": null })),
        bad(json!({ "mac": null })),
        bad(json!({ "mac": "" })),
        bad(json!({ "mac": "3b6a" })),
        bad(json!({ "here": null })),
        bad(json!({ "sign_off": "true" })),
    ]
}

#[test]
fn a_caller_that_cannot_be_read_is_refused_before_the_store() {
    let b = Book::new();
    for object in unreadable() {
        for args in COMMANDS.iter().chain([&["guide"][..]].iter()) {
            let (code, said) = run(&b, Some(&object), args);
            assert!(code == 78 && said.contains("MILLRYTE_CALLER"), "{object} {args:?}: {code} {said}");
        }
        let json = run(&b, Some(&object), &["--json", "list"]).1;
        assert!(json.contains(r#"{"error":"#), "{json}");
        let said = Mcp::start(&b, Some(&object)).call("rulebook_list", json!({}));
        assert!(said.1 && said.0.contains("MILLRYTE_CALLER"), "{object}: {said:?}");
    }
    assert!(!b.db().exists(), "no store was made");
}

/// Agreement, addition A5: `here` and the id must agree with `mac.json`.
#[test]
fn a_call_from_here_names_this_mac_and_one_from_elsewhere_does_not() {
    let here = |here: bool, mac: &str| with(laptop(), json!({ "here": here, "mac": mac, "sign_off": true }));
    let wrong = [here(true, LAPTOP), here(false, TOWER)];
    let b = Book::new();
    role(&b, "records");
    for o in &wrong {
        for args in COMMANDS.iter().chain([&["guide"][..]].iter()) {
            let (code, said) = run(&b, Some(&o.to_string()), args);
            assert!(code == 78 && said.contains("MILLRYTE_CALLER"), "{o} {args:?}: {code} {said}");
        }
        let (said, refused) = Mcp::start(&b, Some(&o.to_string())).call("rulebook_list", json!({}));
        assert!(refused && said.contains("MILLRYTE_CALLER"), "{o}: {said}");
    }
    assert!(!b.db().exists(), "no store was made");

    ok(&b, &laptop(), &PROPOSE);
    let p = b.serve();
    let t = p.choose();
    let had = (rows(&b.db()), count(&b, "SELECT count(*) FROM macs"));
    for o in &wrong {
        for (method, path) in [("GET", "/rules"), ("POST", "/use"), ("POST", "/decide")] {
            let (code, said) = asked(&p, method, path, &header(o), &decision(&b, &t, "activate"));
            assert!(code == 400 && said.contains("which Mac asks"), "{o} {path}: {code} {said}");
        }
        assert_eq!(run(&b, Some(&o.to_string()), &["argue", "R1", "x"]).0, 78);
        assert!(Mcp::start(&b, Some(&o.to_string())).call("rulebook_argue", json!({ "rule": "R1", "text": "x" })).1);
    }
    assert_eq!((rows(&b.db()), count(&b, "SELECT count(*) FROM macs")), had);
    for o in [here(true, TOWER), here(false, LAPTOP)] {
        ok(&b, &o, &["argue", "R1", "x"]);
        assert!(!Mcp::start(&b, Some(&o.to_string())).call("rulebook_list", json!({})).1);
        assert_eq!(asked(&p, "GET", "/rules", &header(&o), &json!({})).0, 200);
    }
    // In safe mode `mac.json` is not read, so there is nothing to agree with. The page is in millryte.rs.
    for o in [here(true, TOWER), here(false, LAPTOP), here(true, LAPTOP), here(false, TOWER)] {
        let safe = |args: &[&str]| {
            let mut c = cmd(&b, Some(&o.to_string()));
            c.env("MILLRYTE_SAFE_MODE", "1").env("HOME", b.0.path().join("home")).args(args);
            c
        };
        assert!(safe(&["list"]).output().unwrap().status.success(), "{o}");
        assert!(!Mcp::with(safe(&["mcp"])).call("rulebook_list", json!({})).1, "{o}");
    }
}

#[test]
fn a_page_request_that_does_not_say_clearly_who_asks_is_refused() {
    let b = Book::new();
    role(&b, "records");
    ok(&b, &laptop(), &PROPOSE);
    let p = b.serve();
    let t = p.choose();
    let had = rows(&b.db());
    let mut heads: Vec<String> = unreadable().iter().map(|o| format!("Millryte-Caller: {o}\r\n")).collect();
    // Twice, also with one that would have the right, and in other spellings.
    heads.push(header(&laptop()) + &header(&tower()));
    heads.push(header(&tower()) + &header(&laptop()).to_uppercase().replace("MILLRYTE-CALLER", "millryte-caller"));
    for h in &heads {
        for (method, path) in
            [("GET", "/"), ("GET", "/rules"), ("GET", "/health"), ("POST", "/use"), ("POST", "/decide")]
        {
            let (code, said) = asked(&p, method, path, h, &decision(&b, &t, "activate"));
            assert!(code == 400 && said.contains("which Mac asks"), "{h} {path}: {code} {said}");
        }
    }
    // A space before the colon does not hide it, and neither do capitals.
    for name in ["Millryte-Caller ", "MILLRYTE-CALLER", "millryte-caller"] {
        let h = header(&laptop()).replace("Millryte-Caller", name);
        assert_eq!(asked(&p, "POST", "/decide", &h, &decision(&b, &t, "activate")).0, 403, "{name:?}");
    }
    // Cut off before the header that says who asks.
    let (code, said) = p.raw(&format!("GET /rules HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n", p.1));
    assert!(code == 400 && said.contains("did not arrive whole"), "{code} {said}");
    assert_eq!(rows(&b.db()), had);
}

// ---- a joined Mac

#[test]
fn a_joined_mac_opens_no_store() {
    let b = Book::new();
    let texts = [
        r#"{"format":1,"role":"joined","id":"3b6a","name":"Laptop","records":{"id":"c01d","name":"Tower"},"macs":[]}"#,
        r#"{"format":1,"role":"joined","id":"3b6a","name":"Laptop"}"#,
        r#"{"format":2,"role":"records","id":"c01d","name":"Tower"}"#,
        r#"{"format":1,"role":"spare","id":"c01d","name":"Tower"}"#,
        "{",
        "",
    ];
    let object = tower().to_string();
    for text in texts {
        let text = &text.replace("3b6a", LAPTOP).replace("c01d", TOWER);
        write_role(&b, text);
        for caller in [None, Some(object.as_str())] {
            for args in COMMANDS {
                let (code, said) = run(&b, caller, args);
                assert!(code == 78 && said.contains("Nothing was done"), "{text} {args:?}: {code} {said}");
            }
        }
        let said = Mcp::start(&b, None).call("rulebook_list", json!({}));
        assert!(said.1 && said.0.contains("Nothing was done"), "{said:?}");
        assert!(!b.db().exists(), "nothing was made");
    }
    role(&b, "joined");
    assert!(run(&b, None, &["list"]).1.contains("joined to Tower"));
    assert_eq!(run(&b, None, &["guide"]).0, 0, "it needs no store");
    let safe = cmd(&b, None).env("MILLRYTE_SAFE_MODE", "1").env("HOME", b.0.path().join("home")).arg("list").output();
    assert!(safe.unwrap().status.success(), "a copy in safe mode is used here");
    // HOME is left out: the Mac is still asked, by the home folder that the system has. That one is the real one, so
    // only a unit test looks at what it finds.
}

#[test]
fn what_already_runs_stops_writing_when_the_mac_is_joined() {
    let b = Book::new();
    let mut m = Mcp::start(&b, None);
    let used = json!({ "statement": "One", "prevents": "p", "stages": ["build"], "scope": "everywhere", "evidence": ["o/r#1"] });
    assert!(!m.call("rulebook_propose", used).1);
    let p = b.serve();
    let t = p.choose();
    let body = decision(&b, &t, "activate");
    role(&b, "joined");
    let had = rows(&b.db());
    let (said, refused) = m.call("rulebook_argue", json!({ "rule": "R1", "text": "x" }));
    assert!(refused && said.contains("joined to Tower"), "{said}");
    assert_eq!(p.post("/decide", body.clone()).0, 503);
    assert_eq!(p.get("/rules").0, 503);
    let (code, health) = p.get("/health");
    assert!(code == 503 && health.contains(r#""status":"failing""#), "{health}");
    assert_eq!(rows(&b.db()), had);
    // And goes on when it has the records again.
    role(&b, "records");
    assert!(!m.call("rulebook_argue", json!({ "rule": "R1", "text": "x" })).1);
    assert_eq!(p.post("/decide", body).0, 400, "the rule changed since, which only a page that is let in is told");
    assert_eq!(b.show(1)["arguments"][0]["from"]["mac"], "Tower");
}

// ---- signing off

#[test]
fn only_a_mac_with_the_right_decides() {
    let b = Book::new();
    role(&b, "records");
    ok(&b, &laptop(), &PROPOSE);
    let p = b.serve();
    let without = [laptop(), with(laptop(), json!({ "sign_off": null })), with(tower(), json!({ "sign_off": false }))];
    let may = header(&with(laptop(), json!({ "sign_off": true })));
    let link = json!({ "token": p.link().unwrap() });
    let refused = |path: &str, body: &Value| {
        let had = rows(&b.db());
        for o in &without {
            let (code, said) = asked(&p, "POST", path, &header(o), body);
            let who = o["mac_name"].as_str().unwrap();
            let why = format!("{who} may not decide about rules. You can allow that in Millryte on Tower.");
            assert_eq!((code, said), (403, why), "{path} {o}");
        }
        assert_eq!(rows(&b.db()), had, "{path}");
    };

    // Each step first without the right, and then with it: what was refused has used nothing up.
    refused("/setup", &link);
    let (code, body) = asked(&p, "POST", "/setup", &may, &link);
    assert_eq!(code, 200, "{body}");
    let first = json!({ "token": token(&body), "passphrase": PASS });
    refused("/choose", &first);
    assert_eq!(asked(&p, "POST", "/choose", &may, &first).0, 200);
    refused("/unlock", &json!({ "passphrase": PASS }));
    let (code, body) = asked(&p, "POST", "/unlock", &may, &json!({ "passphrase": PASS }));
    assert_eq!(code, 200);
    let t = token(&body);
    for (action, state) in [("activate", "active"), ("edit", "active"), ("retire", "retired")] {
        refused("/decide", &decision(&b, &t, action));
        // The right gives nothing by itself.
        assert_eq!(asked(&p, "POST", "/decide", &may, &decision(&b, "a guess", action)).0, 401);
        let (code, said) = asked(&p, "POST", "/decide", &may, &decision(&b, &t, action));
        assert_eq!(code, 200, "{action}: {said}");
        assert_eq!(b.show(1)["state"], state);
    }
    refused("/something-new", &json!({}));
    assert!(run(&b, None, &["show", "R1"]).1.contains("retired by the user on Laptop: because"));
    assert_eq!(b.ok(&["for", "bakery", "build"])["unsigned"], json!([]), "every signature checks out");

    // Reading, and saying that the page is in use, are open to every joined Mac.
    let h = header(&laptop());
    assert_eq!(asked(&p, "POST", "/use", &h, &json!({ "unsent": false })).0, 204);
    for path in ["/", "/health"] {
        assert_eq!(asked(&p, "GET", path, &h, &json!({})).0, 200);
    }
}

#[test]
fn the_right_can_be_switched_off_while_a_page_is_unlocked() {
    let b = Book::new();
    role(&b, "records");
    ok(&b, &laptop(), &PROPOSE);
    let p = b.serve();
    let t = p.choose();
    let rules = |sign_off: bool| {
        let h = header(&with(laptop(), json!({ "sign_off": sign_off }))) + &format!("X-Rulebook-Unlock: {t}\r\n");
        serde_json::from_str::<Value>(&asked(&p, "GET", "/rules", &h, &json!({})).1).unwrap()
    };
    let on = rules(true);
    assert!(on["unlocked"] == true && on.get("may_not_decide").is_none());
    let off = rules(false);
    assert!(off["unlocked"] == false && off["may_not_decide"].as_str().unwrap().starts_with("Laptop may not"));
    assert_eq!(asked(&p, "POST", "/decide", &header(&laptop()), &decision(&b, &t, "activate")).0, 403);
    assert_eq!(b.show(1)["state"], "proposed");
}

#[test]
fn no_command_and_no_agent_tool_decides_whatever_the_object_says() {
    let b = Book::new();
    role(&b, "records");
    ok(&b, &laptop(), &PROPOSE);
    let p = b.serve();
    let t = p.choose();
    for o in [with(laptop(), json!({ "sign_off": true })), tower()] {
        let o = o.to_string();
        for verb in ["activate", "edit", "retire", "decide", "unlock", "choose", "setup"] {
            assert_eq!(run(&b, Some(&o), &[verb, "R1"]).0, 2, "{verb}: there is no such command");
        }
        let mut m = Mcp::start(&b, Some(&o));
        for verb in ["activate", "edit", "retire", "decide", "unlock"] {
            assert!(m.call(&format!("rulebook_{verb}"), json!({ "rule": "R1" })).1, "{verb}");
        }
    }
    assert_eq!(p.decide(&b, &t, 1, "activate", json!({})).0, 200);
    let right = with(laptop(), json!({ "sign_off": true })).to_string();
    let (code, said) = run(&b, Some(&right), &["reword", "R1", "--statement", "Mine"]);
    assert!(code == 1 && said.contains("Only the user"), "{said}");
    let (said, refused) =
        Mcp::start(&b, Some(&right)).call("rulebook_reword", json!({ "rule": "R1", "statement": "Mine" }));
    assert!(refused && said.contains("Only the user"), "{said}");
    let (code, said) = run(&b, Some(&right), &["serve", "--port", "0"]);
    assert!(code == 1 && said.contains("not opened for another Mac"), "{said}");
}

// ---- what a page can change

const SERVE: &str = include_str!("../src/serve.rs");

/// What stands before each `=>` of one `match` in `serve.rs`. It stops at what it cannot read, so that no route is missed.
fn arms(function: &str, of: &str) -> Vec<String> {
    let (_, code) = SERVE.split_once(&format!("\n    fn {function}(")).expect(function);
    let (_, code) = code.split_once(&format!("\n        match {of} {{\n")).expect(of);
    let (code, _) = code.split_once("\n        }\n").expect("its end");
    // rustfmt puts an arm at this depth, and only an arm, a comment or the end of one.
    let lines = code.lines().filter_map(|l| l.strip_prefix("            "));
    let begins = lines.filter(|l| !l.starts_with([' ', '}']) && !l.starts_with("//"));
    begins.map(|l| l.split_once(" => ").unwrap_or_else(|| panic!("cannot read this arm: {l}")).0.to_string()).collect()
}

/// Every route that is not GET or HEAD, as `POST /path`, sorted.
fn changes() -> Vec<String> {
    let text = |p: &str| p.strip_prefix('"').and_then(|p| p.strip_suffix('"')).map(str::to_string);
    let mut all = Vec::new();
    for arm in arms("answer", "asked") {
        match arm.as_str() {
            "_" => {}
            // Goes to `post`, the only one that does.
            r#"l if l.starts_with("POST ")"# => {
                for arm in arms("post", "path").iter().filter(|a| *a != "_") {
                    let paths = arm.split_once(" if ").map_or(arm.as_str(), |(p, _)| p);
                    all.extend(paths.split(" | ").map(|p| match text(p) {
                        Some(p) if p.starts_with('/') => format!("POST {p}"),
                        _ => panic!("cannot read this route: {arm}"),
                    }));
                }
            }
            _ => all.push(text(&arm).unwrap_or_else(|| panic!("cannot read this route: {arm}"))),
        }
    }
    all.retain(|r| !r.starts_with("GET /") && !r.starts_with("HEAD /"));
    all.sort();
    all.dedup();
    all
}

/// Millryte compares this file with its own list of what it passes on, before a release.
#[test]
fn the_list_of_page_changes_is_the_one_in_the_code() {
    // A path can also be asked for outside the two matches. So every text in the code that is one has to be on the list.
    let (code, _) = SERVE.split_once("#[cfg(test)]").unwrap();
    for text in code.split('"') {
        let (method, path) = text.split_once(' ').unwrap_or(("POST", text));
        let is_path = path.len() > 1 && path.starts_with('/') && !path.contains(|c: char| c.is_whitespace());
        if is_path && !["GET", "HEAD"].contains(&method) {
            let route = format!("{method} {path}");
            assert!(changes().contains(&route), "{route} is asked for outside the two matches");
        }
    }
    let want = changes().join("\n") + "\n";
    let has = std::fs::read_to_string("docs/page-changes.txt").unwrap_or_default();
    assert_eq!(has, want, "docs/page-changes.txt is old. It has to be:\n{want}");
}

/// Millryte takes 401, 403, 413 and 415 for "nothing was done". There is no 413 here.
#[test]
fn a_refusal_never_comes_after_a_write() {
    let (code, _) = SERVE.split_once("#[cfg(test)]").unwrap();
    assert_eq!(
        (code.matches("\"401 ").count(), code.matches("\"413 ").count()),
        (1, 0),
        "a new one is tried below, too"
    );

    let b = Book::new();
    role(&b, "records");
    ok(&b, &laptop(), &PROPOSE);
    let p = b.serve();
    let may = header(&with(laptop(), json!({ "sign_off": true })));
    let tables = || {
        let c = rusqlite::Connection::open(b.db()).unwrap();
        // Without `macs`: which Mac asks is noted before a request is judged. That is no change that anyone made.
        let mut q =
            c.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name<>'macs' ORDER BY name").unwrap();
        let names: Vec<String> = q.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        rows_of(&b.db(), &names.iter().map(String::as_str).collect::<Vec<_>>())
    };
    let host = format!("127.0.0.1:{}", p.1);
    let send = |path: &str, header: &str, body: &Value, from: &str, to: &str| {
        let whole = post(path, &host, &format!("http://{host}"), &body.to_string());
        assert!(from.is_empty() || whole.contains(from), "{from}");
        p.raw(&whole.replacen(from, to, 1).replacen("\r\n", &format!("\r\n{header}"), 1))
    };
    let mut tried = Vec::new();
    // The body is one that is let through afterwards, so that only the refusal keeps it from being written.
    let mut each = |path: &str, body: &Value, token: Option<u16>| {
        let had = tables();
        let is = |what: &str, got: (u16, String), want: u16| {
            assert_eq!(got.0, want, "{path}, {what}: {}", got.1);
            assert_eq!(tables(), had, "{path}, {what}: something was written");
        };
        let origin = format!("Origin: http://{host}");
        is("another website", send(path, &may, body, &origin, "Origin: http://a.example"), 403);
        is("no website", send(path, &may, body, &format!("{origin}\r\n"), ""), 403);
        is("another name", send(path, &may, body, &format!("Host: {host}"), "Host: a.example"), 403);
        is("not JSON", send(path, &may, body, "application/json", "text/plain"), 415);
        if path != "/use" {
            is("without the right", send(path, &header(&laptop()), body, "", ""), 403);
        }
        if let Some(want) = token {
            is(
                "a token somebody made up",
                send(path, &may, &with(body.clone(), json!({ "token": "a guess" })), "", ""),
                want,
            );
        }
        let (code, said) = send(path, &may, body, "", "");
        assert!(code == 200 || code == 204, "{path}: {code} {said}");
        assert_eq!(
            tables() != had,
            ["/choose", "/decide"].contains(&path),
            "{path}: whether it writes when let through"
        );
        tried.push(format!("POST {path}"));
        said
    };
    each("/use", &json!({ "unsent": false }), None);
    let right = token(&each("/setup", &json!({ "token": p.link().unwrap() }), Some(403)));
    each("/choose", &json!({ "token": right, "passphrase": PASS }), Some(403));
    let t = token(&each("/unlock", &json!({ "passphrase": PASS }), None));
    each("/decide", &decision(&b, &t, "activate"), Some(401));
    tried.sort();
    assert_eq!(tried, changes(), "every route is tried");
}

// ---- the other program it starts

#[test]
fn the_floor_is_told_who_is_calling() {
    let b = Book::new();
    b.fake_floor();
    let floor = b.0.path().join("floor");
    let was = std::fs::read_to_string(&floor).unwrap();
    let look = "#!/bin/sh\necho \"$MILLRYTE_CALLER\" >> \"$HOME/told\"\n";
    std::fs::write(&floor, was.replacen("#!/bin/sh\n", look, 1)).unwrap();
    let o = laptop();
    let args =
        ["propose", "--from-post", "42", "--statement", "One", "--prevents", "p", "--stages", "build", "--scope", "x"];
    ok(&b, &o, &args);
    let told = std::fs::read_to_string(b.0.path().join("told")).unwrap();
    assert_eq!(told, format!("{o}\n{o}\n"), "to read the post, and to answer there");
}

// ---- the store, there and back

#[test]
fn the_store_of_the_version_before_is_taken_over_and_given_back_row_for_row() {
    let b = Book::new();
    std::fs::copy("tests/made-by-0.1.3.db", b.db()).unwrap();
    let schema =
        "SELECT group_concat(sql, char(10)) FROM (SELECT sql FROM sqlite_master WHERE sql NOT NULL ORDER BY name)";
    let text = || rusqlite::Connection::open(b.db()).unwrap().query_row(schema, [], |r| r.get::<_, String>(0)).unwrap();
    let (had, was) = (rows(&b.db()), text());
    assert_eq!(count(&b, "PRAGMA user_version"), 1);
    assert_eq!(b.keys("bakery", "build"), ["R1", "R2"]);
    assert_eq!(count(&b, "PRAGMA user_version"), 2);
    assert_eq!(rows(&b.db()), had, "not one old row changed");

    role(&b, "records");
    ok(&b, &laptop(), &["applied", "R1", "--on", "x", "--note", "y"]);
    let all = rows(&b.db());
    assert_eq!(all.len(), had.len() + 1);
    assert!(std::fs::read_to_string("README.md").unwrap().contains(BACK), "the README has the way back");
    b.sql(BACK).unwrap();
    assert_eq!((count(&b, "PRAGMA user_version"), text()), (1, was), "the store of the version before");
    assert_eq!(rows(&b.db()), all, "and every row, the new one too");
    // Taken over once more, with the signatures still good.
    assert_eq!(b.keys("bakery", "build"), ["R1", "R2"]);
    assert!(!b.text(&["for", "bakery", "build"]).contains("WARNING"));
}

#[test]
fn many_at_once_take_over_one_store() {
    let b = Book::new();
    std::fs::copy("tests/made-by-0.1.3.db", b.db()).unwrap();
    role(&b, "records");
    let o = laptop().to_string();
    let all: Vec<_> = (0..8)
        .map(|i| {
            let who = (i % 2 == 0).then_some(o.as_str());
            let mut c = cmd(&b, who);
            c.args(["argue", "R1", &format!("number {i}")])
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for c in all {
        let o = c.wait_with_output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    let r = b.show(1);
    let on = |mac: &str| r["arguments"].as_array().unwrap().iter().filter(|a| a["from"]["mac"] == mac).count();
    assert_eq!((on("Laptop"), on("Tower")), (4, 4));
    assert_eq!(count(&b, &format!("SELECT count(*) FROM macs WHERE first=1 AND mac='{TOWER}'")), 1);
}

/// An agent's MCP server of the version before that is still running when this one takes over the store.
#[test]
#[ignore = "needs the version before"]
fn looking_back_an_older_server_with_the_store_open_does_no_harm() {
    let old = std::env::var("RULEBOOK_OLD").expect("RULEBOOK_OLD");
    let b = Book::new();
    std::fs::copy("tests/made-by-0.1.3.db", b.db()).unwrap();
    let mut c = Command::new(old);
    c.env("HOME", b.0.path()).env("RULEBOOK_DB", b.db()).env("RULEBOOK_AGENT", "older").arg("mcp");
    let mut m = Mcp::with(c);
    assert!(!m.call("rulebook_list", json!({})).1);
    role(&b, "records");
    ok(&b, &laptop(), &["argue", "R1", "from the laptop"]);
    let (said, refused) = m.call("rulebook_argue", json!({ "rule": "R1", "text": "from the older one" }));
    assert!(!refused, "{said}");
    ok(&b, &laptop(), &["argue", "R1", "again"]);
    let r = b.show(1);
    let shown: Vec<_> = (0..3).map(|i| r["arguments"][i]["from"]["mac"].clone()).collect();
    assert_eq!(shown, ["Laptop", "Tower", "Laptop"], "its row has no Mac, and belongs to the one it is on");
    assert_eq!((b.keys("bakery", "build").len(), &r["unsigned"]), (2, &json!(0)));
}

/// `RULEBOOK_OLD` is the rulebook of the version before. The same calls in both, on a Mac that was never joined.
#[test]
#[ignore = "needs the version before"]
fn looking_back_nothing_changed_on_a_mac_that_never_joined() {
    let old = std::env::var("RULEBOOK_OLD").expect("RULEBOOK_OLD");
    let play = |program: &str| {
        let b = Book::new();
        std::fs::copy("tests/made-by-0.1.3.db", b.db()).unwrap();
        let mut said = Vec::new();
        for args in
            COMMANDS[..10].iter().copied().chain([&["guide"][..], &["show", "R9"], &["reword", "R1"], &["show", "R3"]])
        {
            for json in [&["--json"][..], &[]] {
                let mut c = Command::new(program);
                c.current_dir(b.0.path())
                    .env("HOME", b.0.path())
                    .env("RULEBOOK_DB", b.db())
                    .env_remove("MILLRYTE_CALLER");
                let o = c.env("RULEBOOK_AGENT", "tester").args(json).args(args).output().unwrap();
                said.push((o.status.code(), hide(&o.stdout), hide(&o.stderr)));
            }
        }
        let left = std::fs::read_dir(b.0.path()).unwrap().count();
        (said, rows(&b.db()).iter().map(|r| hide(r.as_bytes())).collect::<Vec<_>>(), left)
    };
    let (was, is) = (play(&old), play(env!("CARGO_BIN_EXE_rulebook")));
    for ((code, out, err), is) in was.0.into_iter().zip(&is.0) {
        // Since 0.3.1 the list of rules says how many there are.
        let out = out.replace("Active rules for build in", "2 active rules for build in");
        // Since DEV-2313 the guide has one more part.
        let mut is = is.clone();
        if let Some(from) = is.1.find("## When a rule is called unsigned") {
            let to = is.1.find("## While you work").expect("the part that comes next");
            is.1.replace_range(from..to, "");
        }
        assert_eq!((code, out, err), is);
    }
    assert_eq!((was.1, was.2), (is.1, is.2), "the rows, and the files that are left");
}

/// Without the times, which differ between two runs: the digits of what looks like `2026-12-28 09:00:00`.
fn hide(text: &[u8]) -> String {
    let mut s = String::from_utf8_lossy(text).into_owned();
    while let Some(i) = s.as_bytes().windows(19).position(|w| {
        w[..4].iter().all(u8::is_ascii_digit) && (w[4], w[7], w[10], w[13], w[16]) == (b'-', b'-', b' ', b':', b':')
    }) {
        s.replace_range(i..i + 19, "<time>");
    }
    s
}

// ---- MCP

struct Mcp(std::process::Child, BufReader<std::process::ChildStdout>);

impl Mcp {
    fn start(b: &Book, caller: Option<&str>) -> Self {
        let mut c = cmd(b, caller);
        c.arg("mcp");
        Self::with(c)
    }
    fn with(mut c: Command) -> Self {
        let mut c = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let out = BufReader::new(c.stdout.take().unwrap());
        let mut m = Self(c, out);
        // Whatever is wrong, the session keeps its tools.
        assert_eq!(m.ask("tools/list", json!({}))["tools"].as_array().unwrap().len(), 9);
        m
    }
    fn ask(&mut self, method: &str, params: Value) -> Value {
        let m = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        writeln!(self.0.stdin.as_mut().unwrap(), "{m}").unwrap();
        let mut line = String::new();
        self.1.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()["result"].clone()
    }
    /// The answer, and whether it is an error.
    fn call(&mut self, name: &str, args: Value) -> (String, bool) {
        let r = self.ask("tools/call", json!({ "name": name, "arguments": args }));
        (r["content"][0]["text"].as_str().unwrap().to_string(), r["isError"] == true)
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
