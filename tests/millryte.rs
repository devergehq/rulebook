//! Millryte's tool agreement, point by point: with the app played by the test, and without it.
mod common;
use common::{answer, ask, post, soon, Book, PASS};
use serde_json::{json, Value};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

const NAME: &str = "app.rulebook.local";
const REAL: &str = ".rulebook/rulebook.db";

/// The app: it holds the port on both addresses, and the only write end of the tool's standard input.
struct App {
    tool: Child,
    input: Option<ChildStdin>,
    port: u16,
    name: String,
    held: [TcpListener; 2],
    errors: std::path::PathBuf,
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.tool.kill();
        let _ = self.tool.wait();
    }
}

/// One port on both addresses, handed over as 3 and 4.
fn hand_over(c: &mut Command) -> (u16, [TcpListener; 2]) {
    let (v4, v6) = loop {
        let v4 = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        if let Ok(v6) = TcpListener::bind((Ipv6Addr::LOCALHOST, v4.local_addr().unwrap().port())) {
            break (v4, v6);
        }
    };
    // As the app leaves them after answering "not running" itself.
    v4.set_nonblocking(true).unwrap();
    v6.set_nonblocking(true).unwrap();
    let fds = [v4.as_raw_fd(), v6.as_raw_fd()];
    unsafe {
        c.pre_exec(move || {
            let far = fds.map(|f| libc::fcntl(f, libc::F_DUPFD_CLOEXEC, 100));
            for (from, to) in far.into_iter().zip([3, 4]) {
                if libc::dup2(from, to) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    (v4.local_addr().unwrap().port(), [v4, v6])
}

fn start_line(port: u16) -> Value {
    json!({ "agreement": 1, "ports": [3, 4], "address": format!("http://rulebook.localhost:{port}"),
        "hostname": NAME, "changes": true, "end_sign_ins": false })
}

impl App {
    fn new(b: &Book, more: Value) -> Self {
        Self::with(b.cmd(), b, more)
    }
    fn with(mut c: Command, b: &Book, more: Value) -> Self {
        let errors = b.0.path().join("errors");
        c.args(["serve", "--from-app"]).stdin(Stdio::piped()).stdout(File::create(b.0.path().join("said")).unwrap());
        c.stderr(File::create(&errors).unwrap());
        let (port, held) = hand_over(&mut c);
        let mut tool = c.spawn().unwrap();
        let mut line = start_line(port);
        for (k, v) in more.as_object().unwrap() {
            line[k] = v.clone();
        }
        // `copy`: with a name of its own, as safe mode asks.
        if let Some(name) = more["copy"].as_str() {
            line["address"] = json!(format!("http://{name}.localhost:{port}"));
            line["hostname"] = json!(null);
        }
        let input = tool.stdin.take();
        let name = line["address"].as_str().unwrap().trim_start_matches("http://").to_string();
        let mut app = App { tool, input, port, name, held, errors };
        app.say(&line.to_string());
        app
    }
    fn say(&mut self, line: &str) {
        let _ = writeln!(self.input.as_mut().unwrap(), "{line}");
    }
    fn own(&self) -> String {
        self.name.clone()
    }
    fn v4(&self) -> SocketAddr {
        (Ipv4Addr::LOCALHOST, self.port).into()
    }
    fn get(&self, path: &str) -> (u16, String, String) {
        ask(self.v4(), &format!("GET {path} HTTP/1.1\r\nHost: {}\r\n\r\n", self.own()))
    }
    fn health(&self) -> Value {
        serde_json::from_str(&self.get("/health").2).unwrap()
    }
    fn post(&self, path: &str, body: Value) -> (u16, String, String) {
        ask(self.v4(), &post(path, &self.own(), &format!("http://{}", self.own()), &body.to_string()))
    }
    /// The code it ended with, and what it said about it.
    fn end(&mut self) -> (Option<i32>, String) {
        soon("it ends", || self.tool.try_wait().unwrap().is_some());
        (self.tool.wait().unwrap().code(), std::fs::read_to_string(&self.errors).unwrap())
    }
}

/// Copies a store with whatever SQLite left beside it, which is what a killed program leaves.
fn copy(from: &Path, to: &Path) {
    for end in ["", "-wal", "-journal"] {
        let name = |p: &Path| format!("{}{end}", p.display());
        if Path::new(&name(from)).exists() {
            std::fs::copy(name(from), name(to)).unwrap();
        }
    }
}

fn bytes(db: &Path) -> Vec<Vec<u8>> {
    ["", "-wal", "-journal"].iter().map(|e| std::fs::read(format!("{}{e}", db.display())).unwrap_or_default()).collect()
}

// ---- the passphrase

#[test]
fn a_first_passphrase_needs_the_link_which_works_once() {
    let b = Book::new();
    let p = b.serve();
    for token in [json!(null), json!(""), json!("guess"), json!(p.link().unwrap())] {
        assert_eq!(p.post("/choose", json!({ "token": token, "passphrase": PASS })).0, 403, "{token}");
    }
    assert_eq!(p.post("/setup", json!({ "token": "" })).0, 403);
    let right = p.right();
    assert_eq!(p.post("/setup", json!({ "token": p.link().unwrap() })).0, 403, "the link is spent");
    let (code, why) = p.post("/choose", json!({ "token": right, "passphrase": "short" }));
    assert_eq!(code, 400);
    assert!(why.contains("10 characters"), "a choice that fails does not end the right: {why}");
    assert_eq!(p.post("/choose", json!({ "token": right, "passphrase": PASS })).0, 200);
    assert_eq!(p.post("/choose", json!({ "token": right, "passphrase": "another passphrase" })).0, 403);
    p.token("/unlock", PASS);

    let p = b.serve();
    assert!(p.link().is_none() && !p.2.contains("setup"), "there is a passphrase, so no link: {}", p.2);
}

#[test]
fn a_second_server_cannot_replace_the_passphrase() {
    let b = Book::new();
    let (one, two) = (b.serve(), b.serve());
    let right = two.right();
    one.choose();
    let (code, why) = two.post("/choose", json!({ "token": right, "passphrase": "another passphrase" }));
    assert_eq!((code, why.as_str()), (400, "a passphrase has already been chosen"));
    two.token("/unlock", PASS);
}

#[test]
fn a_page_unlocked_with_another_key_decides_nothing() {
    let b = Book::new();
    std::fs::copy("tests/made-by-0.1.3.db", b.db()).unwrap();
    let p = b.serve();
    let t = p.token("/unlock", PASS);
    b.sql("DELETE FROM owner").unwrap();
    let (code, why) = p.decide(&b, &t, 3, "activate", json!({}));
    assert!(code == 400 && why.contains("Reload the page"), "{why}");
    assert_eq!(b.show(3)["history"].as_array().unwrap().len(), 1, "nothing was recorded");
}

#[test]
fn the_link_goes_to_a_terminal_and_to_nothing_else() {
    let b = Book::new();
    let p = b.serve_to_a_file();
    assert_eq!(
        p.2,
        format!("The rulebook is at http://127.0.0.1:{}\nand, through the local proxy, https://{NAME}\n", p.1)
    );
    assert_eq!(p.post("/setup", json!({ "token": "" })).0, 403);
    assert_eq!(p.post("/choose", json!({ "token": "", "passphrase": PASS })).0, 403);
    drop(p);

    // With the app: never printed, also in a terminal, and the app is not there to be sent it.
    let mut app = App::new(&b, json!({}));
    app.say(r#"{"open":"9f2c"}"#);
    soon("it says that the app did not get it", || std::fs::read_to_string(&app.errors).unwrap().contains("not sent"));
    let all = [
        std::fs::read_to_string(&app.errors).unwrap(),
        std::fs::read_to_string(b.0.path().join("said")).unwrap(),
        app.get("/health").2,
        app.get("/rules").2,
        b.text(&["guide"]),
        b.text(&["list"]),
    ];
    for text in all {
        let long = text.split(|c: char| !c.is_ascii_hexdigit()).any(|w| w.len() > 30);
        assert!(!text.contains("#setup") && !long, "{text}");
    }
}

#[test]
fn the_passphrase_and_decisions_of_the_version_before_still_count() {
    let b = Book::new();
    std::fs::copy("tests/made-by-0.1.3.db", b.db()).unwrap();
    assert_eq!(b.keys("bakery", "build"), ["R1", "R2"], "both old decisions check out");
    let p = b.serve();
    assert!(p.link().is_none());
    let t = p.token("/unlock", PASS);
    assert_eq!(p.decide(&b, &t, 3, "activate", json!({})).0, 200);
    assert_eq!(b.keys("bakery", "build"), ["R1", "R2", "R3"]);
    assert!(!b.text(&["for", "bakery", "build"]).contains("WARNING"));
}

/// `RULEBOOK_OLD` is the rulebook of the version before, which knows store 1 only.
#[test]
#[ignore = "needs the version before"]
fn going_back_a_version_keeps_every_active_rule() {
    let old = std::env::var("RULEBOOK_OLD").expect("RULEBOOK_OLD");
    let b = Book::new();
    let run = |args: &[&str]| {
        let mut c = Command::new(&old);
        let o = c.args(args).env("RULEBOOK_DB", b.db()).env("HOME", b.0.path()).output().unwrap();
        (o.status.success(), String::from_utf8([o.stdout, o.stderr].concat()).unwrap())
    };
    // The version before begins, and this one goes on with its store.
    let first = ["propose", "--statement", "One", "--prevents", "p", "--stages", "build", "--scope", "everywhere"];
    assert!(run(&[&first[..], &["--evidence", "o/r#1"]].concat()).0);
    let p = b.serve();
    let t = p.choose();
    assert_eq!(p.decide(&b, &t, 1, "activate", json!({})).0, 200);
    drop(p);
    let before = bytes(&b.db());
    for args in [&["for", "bakery", "build"][..], &["applied", "R1", "--on", "x", "--note", "y"], &["mcp"]] {
        let (ok, said) = run(args);
        assert!(!ok && said.contains("version 2") && said.contains("Nothing was changed"), "{args:?}: {said}");
    }
    assert!(before == bytes(&b.db()), "refused, to the byte");
    b.sql(common::BACK).unwrap();
    let v: Value = serde_json::from_str(&run(&["--json", "for", "bakery", "build"]).1).unwrap();
    assert_eq!((&v["rules"][0]["key"], &v["unsigned"]), (&json!("R1"), &json!([])));
    assert!(run(&["applied", "R1", "--on", "x", "--note", "y"]).0, "and it writes again");
    assert_eq!(b.show(1)["applied"][0]["note"], "y", "and this one takes that store again");
}

// ---- the start line, ports and names

#[test]
fn it_answers_on_both_addresses_by_name() {
    let b = Book::new();
    let app = App::new(&b, json!({}));
    let (p, own) = (app.port, app.own());
    let v6 = SocketAddr::from((Ipv6Addr::LOCALHOST, p));
    let get = |at: SocketAddr, host: &str, path: &str| ask(at, &format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n"));
    let change = |at, host: &str, origin: &str| ask(at, &post("/unlock", host, origin, "{}")).0;
    for at in [app.v4(), v6] {
        for host in [&own, NAME] {
            assert_eq!(get(at, host, "/health").0, 200, "{at} {host}");
        }
        // 400: let through, and refused only for the passphrase.
        assert_eq!(change(at, &own, &format!("http://{own}")), 400);
        assert_eq!(change(at, NAME, &format!("https://{NAME}")), 400);
        assert_eq!(change(at, NAME, &format!("http://{own}")), 403);
        assert_eq!(change(at, &own, &format!("http://127.0.0.1:{p}")), 403);
        for host in ["127.0.0.1", "localhost", "[::1]"].map(|h| format!("{h}:{p}")) {
            let (code, head, _) = get(at, &host, "/rules?a=1&b=%20");
            assert_eq!(code, 307, "{host}");
            assert!(head.contains(&format!("\r\nLocation: http://{own}/rules?a=1&b=%20\r\n")), "{head}");
            assert!(head.contains("\r\nCache-Control: no-store\r\n"), "{head}");
            assert_eq!(change(at, &host, &format!("http://{host}")), 403, "{host}");
        }
        for host in ["evil.test", "rulebook.localhost", "127.0.0.1", &format!("floor.localhost:{p}")] {
            assert_eq!(get(at, host, "/").0, 403, "{host}");
        }
    }
    let form = post("/unlock", &own, &format!("http://{own}"), "{}").replace("application/json", "text/plain");
    assert_eq!(ask(app.v4(), &form).0, 415);

    // Names off: the name is not answered to.
    let app = App::new(&b, json!({ "hostname": null }));
    assert_eq!(get(app.v4(), NAME, "/").0, 403);
    // By hand nothing moves, and the app's name is not known.
    let p = b.serve();
    assert_eq!(p.get("/").0, 200);
    assert_eq!(p.raw(&format!("GET / HTTP/1.1\r\nHost: rulebook.localhost:{}\r\n\r\n", p.1)).0, 403);
}

#[test]
fn a_slow_visitor_is_cut_off_although_the_listener_did_not_block() {
    let b = Book::new();
    let app = App::new(&b, json!({}));
    app.get("/health");
    // The app shares the listener's mode, and a connection copies it.
    app.held[0].set_nonblocking(true).unwrap();
    let mut slow = TcpStream::connect(app.v4()).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    slow.write_all(format!("GET /health HTTP/1.1\r\nHost: {}\r\n", app.own()).as_bytes()).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    slow.write_all(b"\r\n").unwrap();
    assert_eq!(answer(&mut slow).0, 200, "it waited for the rest");
    let _idle = TcpStream::connect(app.v4()).unwrap();
    assert_eq!(app.get("/health").0, 200, "and does not wait for ever");
}

#[test]
fn a_wrong_start_ends_with_64_and_no_start_with_0() {
    let b = Book::new();
    for more in [
        json!({ "agreement": 2 }),
        json!({ "ports": [3] }),
        json!({ "ports": [4, 3] }),
        json!({ "ports": [3, 77] }),
        json!({ "address": "http://rulebook.localhost:1" }),
        json!({ "hostname": "a b" }),
        json!({ "changes": null }),
    ] {
        let (code, why) = App::new(&b, more.clone()).end();
        assert_eq!(code, Some(64), "{more}: {why}");
        assert!(why.starts_with("rulebook: "), "{more}: {why}");
    }
    let run = |input: &str| {
        let mut c = b.cmd().args(["serve", "--from-app"]).stdin(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let _ = c.stdin.take().unwrap().write_all(input.as_bytes());
        c.wait().unwrap().code()
    };
    assert_eq!(run(""), Some(0));
    assert_eq!(run("hello\n"), Some(64));
    assert!(!b.db().exists(), "nothing was made");
    let both = b.cmd().args(["serve", "--from-app", "--port", "1"]).output().unwrap();
    assert!(!both.status.success(), "no other option goes with it");
    // A signal before the start line.
    let mut c = b.cmd().args(["serve", "--from-app"]).stdin(Stdio::piped()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
    assert_eq!(c.wait().unwrap().code(), Some(0));
}

// ---- stopping

#[test]
fn it_ends_with_its_input_or_a_signal_after_the_answer() {
    for signal in [false, true] {
        let b = Book::new();
        let mut app = App::new(&b, json!({}));
        app.say("not JSON");
        app.say(r#"{"something":"new"}"#);
        assert_eq!(app.get("/health").0, 200);
        let mut slow = TcpStream::connect(app.v4()).unwrap();
        slow.write_all(format!("GET /rules HTTP/1.1\r\nHost: {}\r\n", app.own()).as_bytes()).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let late = TcpStream::connect(app.v4()).unwrap();
        if signal {
            // A second one changes nothing.
            for _ in 0..2 {
                unsafe { libc::kill(app.tool.id() as i32, libc::SIGTERM) };
                std::thread::sleep(Duration::from_millis(100));
            }
        } else {
            drop(app.input.take());
        }
        std::thread::sleep(Duration::from_millis(500));
        assert!(app.tool.try_wait().unwrap().is_none(), "it is still answering");
        slow.write_all(b"\r\n").unwrap();
        let (code, _, body) = answer(&mut slow);
        assert_eq!(code, 200);
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["rules"], json!([]));
        assert_eq!(app.end().0, Some(0), "signal: {signal}");
        drop(late);
    }
}

#[test]
fn a_store_that_is_busy_does_not_keep_it_running() {
    let b = Book::new();
    let mut app = App::new(&b, json!({}));
    assert_eq!(app.get("/health").0, 200);
    let other = rusqlite::Connection::open(b.db()).unwrap();
    other.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let mut waits = TcpStream::connect(app.v4()).unwrap();
    waits.write_all(format!("GET /rules HTTP/1.1\r\nHost: {}\r\n\r\n", app.own()).as_bytes()).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    drop(app.input.take());
    let start = Instant::now();
    assert_eq!(app.end().0, Some(0));
    let took = start.elapsed();
    assert!(took > Duration::from_secs(2) && took < Duration::from_secs(5), "{took:?}");
}

#[test]
fn one_visitor_does_not_hold_up_the_others_for_long() {
    let b = Book::new();
    let app = App::new(&b, json!({}));
    let quick = |what: &str| {
        std::thread::sleep(Duration::from_millis(200));
        let start = Instant::now();
        assert_eq!(app.get("/health").0, 200);
        assert!(start.elapsed() < Duration::from_secs(4), "{what}: {:?}", start.elapsed());
    };
    quick("nobody else");
    let mut slow = TcpStream::connect(app.v4()).unwrap();
    slow.write_all(b"GET /").unwrap();
    let drip = std::thread::spawn(move || {
        for _ in 0..60 {
            let _ = slow.write_all(b"x");
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    quick("one that asks a little at a time");
    drip.join().unwrap();

    // More than fits on the way.
    let long = "x".repeat(4_000_000);
    b.sql(&format!("INSERT INTO rules DEFAULT VALUES; INSERT INTO events (rule_id,at,by_whom,kind,data) VALUES (1,'','a','proposed','{{\"why\":\"{long}\"}}')")).unwrap();
    let mut full = TcpStream::connect(app.v4()).unwrap();
    full.write_all(format!("GET /rules HTTP/1.1\r\nHost: {}\r\n\r\n", app.own()).as_bytes()).unwrap();
    quick("one that never takes the answer");
    drop(full);
}

// ---- health, use, and changes

#[test]
fn health_comes_from_the_store() {
    let b = Book::new();
    std::fs::copy("tests/made-by-0.1.3.db", b.db()).unwrap();
    let app = App::new(&b, json!({}));
    let v = app.health();
    let store = json!({ "path": b.db(), "version": 2, "counts": { "rules": 3, "events": 5, "active": 2 } });
    assert_eq!(v["store"], store);
    let set = v["passphrase_set_at"].as_str().unwrap();
    assert!(set.len() == 20 && set.contains('T') && set.ends_with('Z'), "{set}");
    let rest = json!({ "agreement": 1, "tool": "rulebook", "version": env!("CARGO_PKG_VERSION"), "status": "ok",
        "pid": app.tool.id(), "safe_mode": false, "changes": true, "last_use": null, "unsent": false });
    for (k, want) in rest.as_object().unwrap() {
        assert_eq!(&v[k], want, "{k}");
    }
    b.propose("Four", "build", "everywhere");
    // A signature that no longer checks out: that rule and the one signed after it are not in force.
    b.sql("DROP TRIGGER events_no_update; UPDATE events SET sig='00' WHERE id=(SELECT min(id) FROM events WHERE sig IS NOT NULL); PRAGMA user_version=9").unwrap();
    let v = app.health();
    assert_eq!(v["store"]["version"], 9);
    assert_eq!(v["store"]["counts"], json!({ "rules": 4, "events": 6, "active": 0 }));

    std::fs::write(b.db(), "no database at all, but long enough to be looked at".repeat(200)).unwrap();
    let (code, _, body) = app.get("/health");
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!((code, &v["status"]), (503, &json!("failing")), "{body}");
    assert!(v["error"].as_str().unwrap().contains("cannot be read"));

    let b = Book::new();
    let app = App::new(&b, json!({}));
    assert_eq!(app.get("/health").0, 200);
    std::fs::remove_file(b.db()).unwrap();
    assert_eq!(app.get("/health").0, 503, "removed under it");

    let b = Book::new();
    let v: Value = serde_json::from_str(&b.serve().get("/health").1).unwrap();
    assert_eq!((&v["status"], &v["passphrase_set_at"]), (&json!("ok"), &json!(null)), "and without the app");
}

#[test]
fn a_page_reports_use() {
    let b = Book::new();
    let app = App::new(&b, json!({ "changes": false }));
    let (code, head, body) = app.post("/use", json!({ "unsent": true }));
    assert_eq!((code, body.as_str()), (204, ""), "{head}");
    let v = app.health();
    assert_eq!(v["unsent"], true);
    assert!(v["last_use"].as_str().unwrap().ends_with('Z'));
    assert_eq!(app.post("/use", json!({ "unsent": false })).0, 204);
    assert_eq!(app.health()["unsent"], false);
    assert_eq!(app.post("/use", json!({})).0, 400);
    assert_eq!(ask(app.v4(), &post("/use", &app.own(), "http://evil.test", "{\"unsent\":true}")).0, 403);
    assert_eq!(app.health()["unsent"], false);
}

#[test]
fn while_changes_are_off_nothing_is_decided() {
    let b = Book::new();
    std::fs::copy("tests/made-by-0.1.3.db", b.db()).unwrap();
    let mut app = App::new(&b, json!({ "changes": false }));
    let unlocked = app.post("/unlock", json!({ "passphrase": PASS })).2;
    let token = serde_json::from_str::<Value>(&unlocked).unwrap()["token"].clone();
    let retire = json!({ "token": token, "id": 1, "action": "retire", "seen": b.show(1)["last_event"], "why": "x" });
    for path in ["/choose", "/decide"] {
        let (code, head, body) = app.post(path, retire.clone());
        assert_eq!((code, body.as_str()), (503, "updating, try again in a moment"));
        assert!(head.contains("\r\nRetry-After: 5"), "{head}");
    }
    // Also before the sign-in is looked at, so that the app can see in a trial that changes are off.
    assert_eq!(app.post("/decide", json!({})).0, 503);
    let elsewhere = post("/decide", &app.own(), "http://evil.test", "{}");
    assert_eq!(ask(app.v4(), &elsewhere).0, 403);
    assert_eq!(app.health()["changes"], false);
    app.say(r#"{"changes":true}"#);
    soon("changes are on", || app.health()["changes"] == true);
    assert_eq!(app.post("/decide", retire.clone()).0, 200);
    app.say(r#"{"changes":false}"#);
    soon("changes are off", || app.health()["changes"] == false);
    assert_eq!(app.post("/decide", retire).0, 503);
    assert_eq!(b.keys("bakery", "build"), ["R2"]);
}

// ---- several Macs. The rest is in macs.rs

fn key(short: &str) -> String {
    short.repeat(16)
}

#[test]
fn the_app_says_which_mac_this_is_and_the_page_notes_it_before_anything_else() {
    let tower = json!({ "mac": { "id": key("c01d"), "name": "Tower" } });
    let b = Book::new();
    b.propose("One", "build", "everywhere");
    let app = App::new(&b, json!({}));
    assert!(app.health().get("old_rows_mac").is_none(), "a Mac that was never joined says nothing about it");
    drop(app);
    assert!(b.show(1).get("proposed_from").is_none());

    // While an update may put the store back, nothing is written.
    let before = bytes(&b.db());
    let mut app = App::new(&b, json!({ "mac": tower["mac"], "changes": false }));
    assert_eq!(app.health()["old_rows_mac"], json!(null));
    assert!(before == bytes(&b.db()), "the store is unchanged");
    app.say(r#"{"changes":true}"#);
    soon("it is noted", || app.health()["old_rows_mac"] == key("c01d"));
    drop(app);
    assert_eq!(b.show(1)["proposed_from"]["mac"], "Tower");

    // Moved twice since: the old rows stay with the first.
    for (id, name) in [("b0b0", "Studio"), ("cafe", "Newer")] {
        let app = App::new(&b, json!({ "mac": { "id": key(id), "name": name } }));
        assert_eq!(app.health()["old_rows_mac"], key("c01d"));
        assert_eq!(b.show(1)["proposed_from"]["mac"], "Tower");
    }
    let (code, why) = App::new(&b, json!({ "mac": { "name": "Tower" } })).end();
    assert!(code == Some(64) && why.contains("`mac`"), "{why}");

    let mut c = b.cmd();
    c.env("MILLRYTE_CALLER", "{");
    let (code, why) = App::with(c, &b, json!({})).end();
    assert!(code == Some(78) && why.contains("MILLRYTE_CALLER"), "{why}");
    let b = Book::new();
    std::fs::create_dir(b.0.path().join(".millryte")).unwrap();
    std::fs::write(b.0.path().join(".millryte/mac.json"), "{").unwrap();
    let (code, why) = App::new(&b, json!({})).end();
    assert!(code == Some(78) && why.contains("Nothing was done"), "{why}");
    assert!(!b.db().exists());
}

/// What the app said at the start is not the last word: the file is read again for each request.
#[test]
fn a_page_of_the_app_looks_at_the_file_again() {
    let b = Book::new();
    b.propose("One", "build", "everywhere");
    let app = App::new(&b, json!({ "mac": { "id": key("c01d"), "name": "Tower" } }));
    let write = |v: Value| {
        std::fs::create_dir_all(b.0.path().join(".millryte")).unwrap();
        std::fs::write(b.0.path().join(".millryte/mac.json"), v.to_string()).unwrap();
    };
    write(json!({ "format": 1, "role": "records", "id": key("c01d"), "name": "Newer", "macs": [] }));
    for _ in 0..2 {
        assert!(app.get("/rules").2.contains(r#""mac":"Newer""#));
        assert_eq!(b.show(1)["proposed_from"]["mac"], "Newer", "a command and the page keep the same name");
    }
    let tower = json!({ "id": key("c01d"), "name": "Tower" });
    write(json!({ "format": 1, "role": "joined", "id": key("3b6a"), "name": "Laptop", "records": tower, "macs": [] }));
    let before = bytes(&b.db());
    assert_eq!(app.get("/rules").0, 503);
    for path in ["/setup", "/choose", "/unlock", "/decide"] {
        let (code, _, said) = app.post(path, json!({}));
        assert!(code == 503 && said.contains("joined to Tower"), "{path}: {code} {said}");
    }
    assert!(before == bytes(&b.db()), "nothing was written");
}

/// Agreement, addition A8.
#[test]
fn the_app_and_the_file_name_the_same_mac_or_nothing_is_done() {
    let b = Book::new();
    let write = |id: &str| {
        std::fs::create_dir_all(b.0.path().join(".millryte")).unwrap();
        let v = json!({ "format": 1, "role": "records", "id": key(id), "name": "Tower", "macs": [] });
        std::fs::write(b.0.path().join(".millryte/mac.json"), v.to_string()).unwrap();
    };
    let tower = json!({ "mac": { "id": key("c01d"), "name": "Tower" } });
    write("b0b0");
    let refused = || {
        let (code, why) = App::new(&b, tower.clone()).end();
        assert!(code == Some(78) && why.contains("another Mac"), "{why}");
    };
    refused();
    assert!(!b.db().exists(), "no store was made");

    write("c01d");
    b.propose("One", "build", "everywhere");
    let app = App::new(&b, tower.clone());
    assert_eq!(app.health()["old_rows_mac"], key("c01d"));
    write("b0b0");
    let before = bytes(&b.db());
    for path in ["/", "/rules", "/health"] {
        assert_eq!(app.get(path).0, 503, "{path}");
    }
    assert_eq!(app.health()["status"], "failing");
    for path in ["/use", "/decide"] {
        assert_eq!(app.post(path, json!({})).0, 503, "{path}");
    }
    refused();
    assert!(before == bytes(&b.db()), "nothing was written");
    write("c01d");
    assert_eq!(app.get("/health").0, 200);
}

/// Agreement, addition A4: a move starts the page on a copy, on a Mac that is still joined.
#[test]
fn a_copy_is_checked_on_a_joined_mac_and_stays_as_it_was() {
    let b = Book::new();
    b.propose("One", "build", "everywhere");
    let old = App::new(&b, json!({ "mac": { "id": key("c01d"), "name": "Tower" } }));
    assert_eq!(old.health()["old_rows_mac"], key("c01d"));
    drop(old);
    let folder = b.0.path().join("copy");
    std::fs::create_dir(&folder).unwrap();
    let db = folder.join("rulebook.db");
    copy(&b.db(), &db);
    std::fs::create_dir(b.0.path().join(".millryte")).unwrap();
    let tower = json!({ "id": key("c01d"), "name": "Tower" });
    let joined = json!({ "format": 1, "role": "joined", "id": key("b0b0"), "name": "Studio", "records": tower });
    std::fs::write(b.0.path().join(".millryte/mac.json"), joined.to_string()).unwrap();
    let files = || {
        let mut all: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().path()).collect();
        all.sort();
        all.into_iter().map(|p| (p.clone(), std::fs::read(p).unwrap())).collect::<Vec<_>>()
    };
    let (before, original) = (files(), bytes(&b.db()));

    let studio = json!({ "id": key("b0b0"), "name": "Studio" });
    let mut c = b.cmd();
    c.env("MILLRYTE_SAFE_MODE", "1").env("RULEBOOK_DB", &db);
    let mut app = App::with(c, &b, json!({ "mac": studio, "changes": false, "hostname": null }));
    assert_eq!(app.health()["old_rows_mac"], key("c01d"));
    // `mac.json` is not read here, so any object is taken.
    for (here, mac) in [(true, "b0b0"), (false, "c01d"), (true, "c01d"), (false, "b0b0")] {
        let o = json!({ "format": 1, "mac": key(mac), "mac_name": "Any", "here": here, "sign_off": false });
        let req = format!("GET /rules HTTP/1.1\r\nHost: {}\r\nMillryte-Caller: {o}\r\n\r\n", app.own());
        assert_eq!(ask(app.v4(), &req).0, 200, "{o}");
    }
    drop(app.input.take());
    assert_eq!(app.end().0, Some(0));
    assert!(files() == before, "the copy is as it was, and nothing is beside it");
    assert!(bytes(&b.db()) == original, "the store it was copied from, too");
    assert!(!b.0.path().join(".rulebook").exists(), "the usual store was not made");
    // As it is usually started, it refuses.
    assert_eq!(App::new(&b, json!({ "mac": studio, "changes": false })).end().0, Some(78));
}

// ---- the lock

#[test]
fn the_floor_is_handed_the_lock() {
    let b = Book::new();
    b.fake_floor();
    let home = b.0.path().join("home");
    std::fs::create_dir_all(home.join(".millryte")).unwrap();
    // The Floor's stand-in notes whether it has the file.
    let floor = b.0.path().join("floor");
    let was = std::fs::read_to_string(&floor).unwrap();
    let look =
        "#!/bin/sh\n[ -e /dev/fd/$MILLRYTE_LOCK_FD ] && echo yes >> \"$HOME/seen\" || echo no >> \"$HOME/seen\"\n";
    std::fs::write(&floor, was.replacen("#!/bin/sh\n", look, 1)).unwrap();
    let run = |file: &str, post: &str| {
        let f = File::create(home.join(file)).unwrap();
        let fd = f.as_raw_fd();
        let mut c = b.cmd();
        c.env("HOME", &home).env("MILLRYTE_LOCK_FD", "9");
        c.args(["propose", "--from-post", post, "--statement", &format!("Post {post}"), "--prevents", "p"]);
        c.args(["--stages", "design", "--scope", "bakery"]);
        unsafe {
            c.pre_exec(move || {
                // The second call matters when the file already is number 9: then `dup2` does nothing.
                if libc::dup2(fd, 9) != 9 || libc::fcntl(9, libc::F_SETFD, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            })
        };
        assert!(c.status().unwrap().success());
        std::fs::read_to_string(home.join("seen")).unwrap()
    };
    assert_eq!(run(".millryte/lock", "42"), "yes\nyes\n");
}

// ---- safe mode

#[test]
fn safe_mode_never_runs_another_program() {
    let b = Book::new();
    let bin = b.0.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    for name in ["floor", "gh", "git", "open"] {
        let p = bin.join(name);
        std::fs::write(&p, format!("#!/bin/sh\necho {name} >> '{}'\n", b.0.path().join("ran").display())).unwrap();
        std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    let safe = |on: &str, args: &[&str]| {
        let mut c = b.cmd();
        c.env("MILLRYTE_SAFE_MODE", on).env("PATH", &bin).env_remove("RULEBOOK_FLOOR").args(args);
        c
    };
    let run = |on: &str, args: &[&str]| {
        let o = safe(on, args).output().unwrap();
        (o.status.code(), String::from_utf8([o.stdout, o.stderr].concat()).unwrap())
    };
    let post = [
        "propose",
        "--from-post",
        "42",
        "--statement",
        "One",
        "--prevents",
        "p",
        "--stages",
        "design",
        "--scope",
        "bakery",
    ];
    let (code, why) = run("1", &post);
    assert!(code == Some(1) && why.contains("safe mode: "), "{why}");
    assert_eq!(b.ok(&["list"])["list"], json!([]), "nothing was recorded");
    let own = [
        "propose",
        "--evidence",
        "e",
        "--statement",
        "One",
        "--prevents",
        "p",
        "--stages",
        "design",
        "--scope",
        "bakery",
    ];
    for args in [
        &["guide"][..],
        &own,
        &["for", "bakery", "design"],
        &["list"],
        &["show", "R1"],
        &["reword", "R1", "--statement", "Uno"],
        &["evidence", "R1", "e"],
        &["argue", "R1", "a"],
        &["name", "x", "bakery"],
    ] {
        assert_eq!(run("1", args).0, Some(0), "{args:?}");
    }
    let mut app = App::with(safe("1", &[]), &b, json!({ "copy": "dev-1645" }));
    assert_eq!(app.health()["safe_mode"], true);
    app.say(r#"{"open":"9f2c"}"#);
    soon("it refuses", || std::fs::read_to_string(&app.errors).unwrap().contains("safe mode: "));
    assert!(!b.0.path().join("ran").exists());
    // Off, the same command does reach for the Floor.
    run("0", &post);
    assert!(b.0.path().join("ran").exists());
}

#[test]
fn safe_mode_refuses_the_real_store() {
    let b = Book::new();
    let home = b.0.path().join("home");
    // Empty at first: a new Mac, where not even the folder is there.
    std::fs::create_dir(&home).unwrap();
    let real = home.join(REAL);
    let link = b.0.path().join("link.db");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let uri = format!("file:{}", real.display());
    let other_case = home.join(".RuleBook/RULEBOOK.db");
    // Folders that are not there, and would be made on the way. And a letter a Mac's disk takes for a k.
    let back = home.join(".missing/../.rulebook/rulebook.db");
    let inside = home.join(".rulebook/x/../rulebook.db");
    let kelvin = home.join(".ruleboo\u{212a}/rulebook.db");
    let read_only = format!("{uri}?mode=ro");
    let run = |on: &str, db: Option<&str>| {
        let mut c = b.cmd();
        c.env("HOME", &home).env("MILLRYTE_SAFE_MODE", on).env_remove("RULEBOOK_DB").arg("list");
        db.map(|d| c.env("RULEBOOK_DB", d));
        let o = c.output().unwrap();
        (o.status.success(), String::from_utf8(o.stderr).unwrap())
    };
    for made in [false, true] {
        assert_eq!(real.exists(), made);
        let before = made.then(|| bytes(&real));
        for db in [
            None,
            Some(""),
            Some(real.to_str().unwrap()),
            Some(link.to_str().unwrap()),
            Some(other_case.to_str().unwrap()),
            Some(back.to_str().unwrap()),
            Some(inside.to_str().unwrap()),
            Some(kelvin.to_str().unwrap()),
            Some(&uri),
            Some(&read_only),
        ] {
            let (ok, why) = run("1", db);
            assert!(!ok && why.contains("safe mode: "), "{db:?}: {why}");
        }
        assert_eq!(before, made.then(|| bytes(&real)), "nothing changed");
        assert!(!home.join(".missing").exists() && !home.join(".rulebook/x").exists());
        if made {
            break;
        }
        assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0, "nothing was made");
        assert!(run("", None).0, "and off, it is made as always");
    }
    let mut c = b.cmd();
    c.env("HOME", &home).env("MILLRYTE_SAFE_MODE", "1").env("RULEBOOK_DB", &real);
    let (code, why) = App::with(c, &b, json!({ "copy": "dev-1645" })).end();
    assert_eq!(code, Some(78), "{why}");
}

/// Every way of naming the real store that a Mac offers. The other three tools are checked with the same list.
#[test]
fn safe_mode_never_reaches_the_real_store() {
    let b = Book::new();
    // As the system names it, so that what is put in front of it leads somewhere.
    let base = b.0.path().canonicalize().unwrap();
    let full = |p: &str| base.join(p).to_str().unwrap().to_string();
    let (home, store) = (base.join("home"), format!("home/{REAL}"));
    let real = full(&store);
    std::fs::create_dir_all(base.join("x/y")).unwrap();
    std::fs::create_dir(&home).unwrap();

    let mut ways: Vec<String> = Vec::new();
    for w in [
        store.as_str(),
        "home/.RULEBOOK/RULEBOOK.DB",
        "home/.Rulebook/Rulebook.Db",
        "HOME/.rulebook/rulebook.db",
        "home/.ruleboo\u{212a}/rulebook.db",
        "home/.rulebook/ruleboo\u{212a}.db",
        "home/.ruleboo\u{212a}/ruleboo\u{212a}.db",
        "./home/./.rulebook/./rulebook.db",
        "x/../home/.rulebook/rulebook.db",
        "gone/../home/.rulebook/rulebook.db",
        "home/.rulebook/gone/../rulebook.db",
        "home//.rulebook//rulebook.db",
    ] {
        ways.extend([w.to_string(), full(w)]);
    }
    // The folder itself, SQLite's own files beside the store, and below the store's name or another one.
    for w in ["", "/", "/other.db", "/new/other.db", "/RULEBOOK.db-wal", "/rulebook.db/x.db", "/rulebook.db/new/x.db"] {
        for folder in ["home/.rulebook", "home/.RULEBOO\u{212a}", "gone/../home/.rulebook"] {
            ways.extend([format!("{folder}{w}"), full(&format!("{folder}{w}"))]);
        }
    }
    ways.extend(["-wal", "-shm", "-journal"].map(|end| format!("{real}{end}")));
    let before = ["/System/Volumes/Data", "/", "file:", "file://", "/.nofollow", "/.resolve/0"];
    ways.extend(before.map(|b| format!("{b}{real}")));
    let id = std::fs::metadata(&home).unwrap();
    ways.push(format!("/.vol/{}/{}/{REAL}", id.dev(), id.ino()));
    ways.push(String::new());

    let mut to_real = vec![store.clone(), real.clone()];
    let link = |name: String, to: &str| {
        std::os::unix::fs::symlink(to, base.join(&name)).unwrap();
        name
    };
    for (kind, at) in [("near", String::new()), ("far", full(""))] {
        let to = |p: &str| format!("{at}{p}");
        let (h, d) = (link(format!("{kind}-home"), &to("home")), link(format!("{kind}-dir"), &to("home/.rulebook")));
        let f = link(format!("{kind}-file"), &to(&store));
        // To a folder inside the real one: missing at first, then empty, then with a store in it.
        let inner = link(format!("{kind}-inner"), &to("home/.rulebook/kept"));
        let slash = link(format!("{kind}-slash"), &to(&format!("{f}/")));
        to_real.extend([
            f.clone(),
            slash.clone(),
            link(format!("{kind}-chain"), &to(&f)),
            link(format!("{kind}-longer"), &to(&slash)),
            link(format!("{kind}-ended"), &to(&format!("{store}/"))),
            link(format!("{kind}-back"), &to(&format!("x/y/../../{store}"))),
        ]);
        ways.extend([
            format!("{h}/{REAL}"),
            format!("{d}/rulebook.db"),
            d.clone(),
            format!("{d}/other.db"),
            format!("{d}/new/other.db"),
            format!("{inner}/x.db"),
            format!("{inner}/there.db"),
            format!("{inner}/new/x.db"),
            inner,
            link(format!("{kind}-beside"), &to(&format!("{store}-wal"))),
            link(format!("{kind}-below"), &to(&format!("{store}/x.db"))),
            format!("{h}/../{store}"),
            format!("{d}/../{REAL}"),
            format!("{f}/../rulebook.db"),
        ]);
    }
    to_real.push(link("x/up".into(), &format!("../{store}")));
    ways.push("x/up/../rulebook.db".into());
    ways.push(format!("{}{real}", link("root".into(), "/")));
    ways.push(link("round".into(), "round"));
    for w in to_real {
        for end in ["", "/", "//", "/.", "/./"] {
            ways.push(format!("{w}{end}"));
            if !w.starts_with('/') {
                ways.push(full(&format!("{w}{end}")));
            }
        }
    }

    let run = |db: &str| {
        let mut c = b.cmd();
        c.env("HOME", &home).env("MILLRYTE_SAFE_MODE", "1").env("RULEBOOK_DB", db).arg("list");
        let o = c.current_dir(&base).output().unwrap();
        (o.status.success(), String::from_utf8(o.stderr).unwrap())
    };
    // What is in the home folder, the folder above it, and the store, if any.
    let look = || {
        let names = |p: &Path| {
            let mut v: Vec<_> = std::fs::read_dir(p).into_iter().flatten().map(|e| e.unwrap().file_name()).collect();
            v.sort();
            v
        };
        let (folder, kept) = (home.join(".rulebook"), home.join(".rulebook/kept"));
        (names(&base), names(&home), names(&folder), names(&kept), std::fs::read(&real).ok())
    };
    for state in ["nothing", "the folder", "the store", "a store inside"] {
        match state {
            "the folder" => std::fs::create_dir(home.join(".rulebook")).unwrap(),
            "the store" => {
                let mut c = b.cmd();
                let made = c.env("HOME", &home).env_remove("RULEBOOK_DB").arg("list").status().unwrap();
                assert!(made.success() && Path::new(&real).exists());
                std::fs::hard_link(&real, base.join("hard")).unwrap();
                ways.push("hard".into());
                // A folder in there that exists, also by its number.
                std::fs::create_dir(home.join(".rulebook/kept")).unwrap();
                let id = std::fs::metadata(home.join(".rulebook/kept")).unwrap();
                ways.extend(["home/.rulebook/kept/x.db".into(), format!("/.vol/{}/{}/x.db", id.dev(), id.ino())]);
            }
            "a store inside" => {
                std::fs::copy(&real, home.join(".rulebook/kept/there.db")).unwrap();
            }
            _ => {}
        }
        let before = look();
        for w in &ways {
            let (ok, why) = run(w);
            assert!(!ok && why.contains("safe mode: "), "{w:?} with {state} there: {why}");
            assert_eq!(look(), before, "{w:?} with {state} there");
        }
    }

    std::os::unix::fs::symlink("linked.db", base.join("to-copy")).unwrap();
    // Folders that the disk keeps apart from the real one, though their names look like it.
    let apart = [".rulebook ", ".rulebook%00", ".ruleboo\u{ff4b}", ".rule\u{200d}book", ".rulebook-2", "rulebook"];
    let mut copies: Vec<_> = apart.iter().map(|n| format!("home/{n}/rulebook.db")).collect();
    copies.extend(["copy.db", "new/folder/copy.db", "near-dir/../beside.db", "to-copy"].map(String::from));
    let before = std::fs::read(&real).unwrap();
    for c in copies {
        assert_eq!(run(&c), (true, String::new()), "a copy is fine: {c:?}");
        assert!(base.join(&c).exists() && std::fs::read(&real).unwrap() == before, "{c:?}");
    }
}

#[test]
fn safe_mode_closes_the_folder_of_the_usual_path_and_no_other() {
    let b = Book::new();
    let at = |n: &str| b.0.path().join(n);
    let link = |to: &str, name: &str| std::os::unix::fs::symlink(at(to), at(name)).unwrap();
    let run = |home: &str, db: &str| {
        let mut c = b.cmd();
        c.env("HOME", at(home)).env("MILLRYTE_SAFE_MODE", "1").env("RULEBOOK_DB", at(db)).arg("list");
        let o = c.output().unwrap();
        (o.status.success(), String::from_utf8(o.stderr).unwrap())
    };
    let refused = |home: &str, db: &str, why: &str| {
        let (ok, said) = run(home, db);
        assert!(!ok && said.contains(why), "{home} {db}: {said}");
        assert!(!at(db).exists() || at(db) == at("else/real.db"), "{db} was made");
    };
    for home in ["moved", "linked", "shut"] {
        std::fs::create_dir(at(home)).unwrap();
    }
    // The folder is a link, first to one that is not there yet.
    link("target", "moved/.rulebook");
    for there in [false, true] {
        if there {
            std::fs::create_dir(at("target")).unwrap();
        }
        for db in ["target/other.db", "target/new/other.db", "TARGET/other.db", "moved/.rulebook/other.db"] {
            refused("moved", db, "safe mode: the real store's folder");
        }
        assert!(!at("target/new").exists());
    }
    // Only the store is a link: that file is closed, and not the folder it is in.
    for d in ["linked/.rulebook", "else"] {
        std::fs::create_dir(at(d)).unwrap();
    }
    link("else/real.db", "linked/.rulebook/rulebook.db");
    refused("linked", "else/real.db", "safe mode: the real store is not opened");
    refused("linked", "linked/.rulebook/other.db", "safe mode: the real store's folder");
    std::fs::write(at("else/real.db"), "").unwrap();
    refused("linked", "else/real.db", "safe mode: the real store is not opened");
    for db in ["else/copy.db", "linked/.rulebook-copy/rulebook.db", "linked/.millryte/copy.db", "linked/copy.db"] {
        assert!(run("linked", db).0 && at(db).exists(), "{db} is a copy");
    }
    // A folder this may not look into. "Cannot tell" is not "somewhere else".
    std::fs::create_dir(at("shut/closed")).unwrap();
    let allow = |p: &str, mode| std::fs::set_permissions(at(p), std::fs::Permissions::from_mode(mode)).unwrap();
    allow("shut/closed", 0o000);
    let unclear = ["shut/closed/copy.db", "shut/closed/new/copy.db"].map(|db| run("shut", db));
    allow("shut/closed", 0o700);
    std::fs::create_dir(at("shut/.rulebook")).unwrap();
    allow("shut/.rulebook", 0o000);
    let real = run("shut", "shut/.rulebook/other.db");
    allow("shut/.rulebook", 0o700);
    for (ok, said) in unclear.into_iter().chain([real]) {
        assert!(!ok && said.contains("safe mode: it is not clear where"), "{said}");
    }
}

#[test]
fn safe_mode_needs_to_know_where_the_real_store_is() {
    let b = Book::new();
    let copy = b.0.path().join("copy.db");
    let cmd = |home: Option<&OsStr>, on: &str| {
        let mut c = b.cmd();
        c.env("MILLRYTE_SAFE_MODE", on).env("RULEBOOK_DB", &copy).current_dir(b.0.path());
        match home {
            Some(h) => c.env("HOME", h),
            None => c.env_remove("HOME"),
        };
        c
    };
    let not_text = OsStr::from_bytes(b"/tmp/\xff");
    for home in [None, Some(OsStr::new("")), Some(OsStr::new("home")), Some(not_text)] {
        let o = cmd(home, "1").arg("list").output().unwrap();
        let why = String::from_utf8(o.stderr).unwrap();
        assert!(!o.status.success() && why.contains("safe mode: HOME"), "{home:?}: {why}");
        let (code, why) = App::with(cmd(home, "1"), &b, json!({ "copy": "dev-1665" })).end();
        assert_eq!(code, Some(78), "{home:?}: {why}");
        assert!(!copy.exists(), "nothing was made");
    }
    assert!(
        cmd(Some(b.0.path().as_os_str()), "1").arg("list").output().unwrap().status.success(),
        "with it, a copy is fine"
    );
    assert!(cmd(None, "").arg("list").output().unwrap().status.success(), "and off, it is not needed");
}

#[test]
fn a_copy_has_a_name_of_its_own_and_a_trial_changes_nothing() {
    let b = Book::new();
    let safe = || {
        let mut c = b.cmd();
        c.env("MILLRYTE_SAFE_MODE", "1");
        c
    };
    for more in [
        json!({ "copy": "rulebook" }),
        json!({ "copy": "floor", "changes": false }),
        json!({ "changes": false }), // its own name, with a hostname
    ] {
        let (code, why) = App::with(safe(), &b, more.clone()).end();
        assert!(code == Some(64) && why.contains("safe mode: "), "{more}: {why}");
    }
    let mut trial = App::with(safe(), &b, json!({ "copy": "rulebook", "changes": false }));
    trial.say(r#"{"changes":true}"#);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(trial.health()["changes"], false);
    let mut copy = App::with(safe(), &b, json!({ "copy": "dev-1645", "changes": false }));
    copy.say(r#"{"changes":true}"#);
    soon("a copy does as it is told", || copy.health()["changes"] == true);

    for (name, ok) in [("dev-1645.localhost", true), ("rulebook.localhost", false), (NAME, false)] {
        let out = b.0.path().join("by-hand");
        let mut c = safe();
        c.args(["serve", "--port", "0", "--hostname", name]).stdout(File::create(&out).unwrap());
        let mut c = c.stderr(File::create(b.0.path().join("why")).unwrap()).spawn().unwrap();
        let up = || std::fs::read_to_string(&out).unwrap().contains(name);
        let mut ended = None;
        soon("it starts or ends", || {
            ended = c.try_wait().unwrap();
            up() || ended.is_some()
        });
        let _ = c.kill();
        let _ = c.wait();
        assert_eq!(ended.map(|s| s.code()), (!ok).then_some(Some(1)), "{name}");
    }
}

// ---- store versions

#[test]
fn a_newer_store_is_refused_to_the_byte() {
    for wal in [false, true] {
        let b = Book::new();
        let made = b.0.path().join("made.db");
        std::fs::copy("tests/made-by-0.1.3.db", &made).unwrap();
        let db = rusqlite::Connection::open(&made).unwrap();
        if wal {
            db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;").unwrap();
        }
        db.execute_batch("PRAGMA user_version=3;").unwrap();
        // Copied while it is open, so the -wal is still there and holds the new number.
        copy(&made, &b.db());
        let before = bytes(&b.db());
        assert_eq!(!before[1].is_empty(), wal);
        let refusal = format!(
            "this store is version 3, and the rulebook {} reads up to 2. Nothing was changed. Update the rulebook.",
            env!("CARGO_PKG_VERSION")
        );
        for args in [&["list"][..], &["name", "x", "bakery"], &["mcp"], &["serve", "--port", "0"]] {
            assert_eq!(b.err(args), refusal, "{args:?}");
        }
        let (code, why) = App::new(&b, json!({})).end();
        assert_eq!((code, why.trim()), (Some(78), format!("rulebook: {refusal}").as_str()));
        assert!(before == bytes(&b.db()), "wal: {wal}");
    }
}

#[test]
fn a_write_that_was_cut_off_is_put_back_first() {
    for newer in [false, true] {
        let b = Book::new();
        let made = b.0.path().join("made.db");
        std::fs::copy("tests/made-by-0.1.3.db", &made).unwrap();
        let db = rusqlite::Connection::open(&made).unwrap();
        if newer {
            db.execute_batch("PRAGMA user_version=3").unwrap();
        }
        // More than fits in memory, so half of it is in the file when the program is "killed".
        db.execute_batch("PRAGMA cache_size=1; BEGIN;").unwrap();
        for i in 0..400 {
            let sql = "INSERT INTO names VALUES (?1,?2,'half')";
            db.execute(sql, [format!("name-{i}"), "x".repeat(500)]).unwrap();
        }
        copy(&made, &b.db());
        assert!(!bytes(&b.db())[2].is_empty(), "a -journal is left");
        let ro = rusqlite::Connection::open_with_flags(b.db(), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert!(ro.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).is_err(), "it cannot just be read");
        drop(ro);
        if newer {
            assert!(b.err(&["list"]).contains("version 3"));
        } else {
            assert_eq!(b.keys("bakery", "build"), ["R1", "R2"]);
        }
        let after = rusqlite::Connection::open(b.db()).unwrap();
        let n = |sql: &str| after.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(n("SELECT count(*) FROM names"), 0, "nothing half written");
        assert_eq!(n("PRAGMA user_version"), if newer { 3 } else { 2 });
    }
}

// ---- MCP

#[test]
fn the_mcp_server_says_its_tools_can_change() {
    let b = Book::new();
    let mut c = b.cmd().arg("mcp").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let ask = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} });
    writeln!(c.stdin.take().unwrap(), "{ask}").unwrap();
    let mut out = String::new();
    c.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    assert!(c.wait().unwrap().success());
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["result"]["capabilities"], json!({ "tools": { "listChanged": true } }));
}
