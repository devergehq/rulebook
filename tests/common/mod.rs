//! What the tests share.
#![allow(dead_code)]
use serde_json::{json, Value};
use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use tempfile::TempDir;

pub const PASS: &str = "correct horse battery";

/// The way back from store 2 to store 1, as the README has it.
pub const BACK: &str = "BEGIN; DROP TABLE callers; DROP TABLE macs; PRAGMA user_version=1; COMMIT;";

pub struct Book(pub TempDir);

/// A server run by hand, its port, and all it printed.
pub struct Page(pub Child, pub u16, pub String);
impl Drop for Page {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Book {
    pub fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }
    pub fn db(&self) -> PathBuf {
        self.0.path().join("r.db")
    }
    pub fn cmd(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_rulebook"));
        // A home folder of its own, so that nothing depends on the Mac this runs on.
        c.current_dir(self.0.path())
            .env("HOME", self.0.path())
            .env_remove("MILLRYTE_CALLER")
            .env("RULEBOOK_DB", self.db())
            .env("RULEBOOK_AGENT", "tester")
            .env("RULEBOOK_FLOOR", self.0.path().join("floor"));
        c
    }
    pub fn run(&self, args: &[&str]) -> Value {
        let o = self.cmd().arg("--json").args(args).output().unwrap();
        serde_json::from_slice(&o.stdout).unwrap_or_else(|_| panic!("{args:?}: {}", String::from_utf8_lossy(&o.stderr)))
    }
    pub fn ok(&self, args: &[&str]) -> Value {
        let v = self.run(args);
        assert!(v["error"].is_null(), "{args:?}: {v}");
        v
    }
    pub fn err(&self, args: &[&str]) -> String {
        let v = self.run(args);
        v["error"].as_str().unwrap_or_else(|| panic!("{args:?} should fail: {v}")).to_string()
    }
    pub fn text(&self, args: &[&str]) -> String {
        String::from_utf8(self.cmd().args(args).output().unwrap().stdout).unwrap()
    }
    pub fn propose(&self, statement: &str, stages: &str, scope: &str) -> i64 {
        let v = self.ok(&[
            "propose",
            "--statement",
            statement,
            "--prevents",
            "a failure",
            "--stages",
            stages,
            "--scope",
            scope,
            "--evidence",
            "o/r#1 | it broke",
            "--evidence",
            "o/r#2",
        ]);
        v["id"].as_i64().unwrap()
    }
    pub fn show(&self, id: i64) -> Value {
        self.ok(&["show", &id.to_string()])["rule"].clone()
    }
    /// In a terminal, as a person runs it.
    pub fn serve(&self) -> Page {
        let (mut ours, mut theirs) = (0, 0);
        assert_eq!(unsafe { libc::openpty(&mut ours, &mut theirs, null_mut(), null_mut(), null_mut()) }, 0);
        // The server must not hold our end, or the terminal would never close.
        unsafe { libc::fcntl(ours, libc::F_SETFD, libc::FD_CLOEXEC) };
        let (ours, theirs) = unsafe { (File::from_raw_fd(ours), File::from_raw_fd(theirs)) };
        self.serve_to(ours, theirs.into())
    }
    /// As an agent runs it: the output goes to a file.
    pub fn serve_to_a_file(&self) -> Page {
        let path = self.0.path().join("out");
        let file = File::create(&path).unwrap();
        self.serve_to(File::open(path).unwrap(), file.into())
    }
    fn serve_to(&self, mut out: File, to: Stdio) -> Page {
        // Run by hand, the end of standard input means nothing.
        let args = ["serve", "--port", "0", "--hostname", "app.rulebook.local"];
        let c = self.cmd().args(args).stdin(Stdio::null()).stdout(to).spawn().unwrap();
        unsafe { libc::fcntl(out.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
        let mut p = Page(c, 0, String::new());
        let mut more = |p: &mut Page| {
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = out.read(&mut buf) {
                p.2 += &String::from_utf8_lossy(&buf[..n]);
            }
        };
        soon("the server starts", || {
            more(&mut p);
            p.2.contains("https://app.rulebook.local")
        });
        p.1 = p.2.lines().next().unwrap().trim().rsplit(':').next().unwrap().parse().unwrap();
        // It answers only once it has printed everything.
        assert_eq!(p.get("/health").0, 200);
        more(&mut p);
        p
    }
    pub fn sql(&self, sql: &str) -> rusqlite::Result<()> {
        rusqlite::Connection::open(self.db()).unwrap().execute_batch(sql)
    }
    pub fn keys(&self, project: &str, stage: &str) -> Vec<String> {
        let v = self.ok(&["for", project, stage]);
        v["rules"].as_array().unwrap().iter().map(|r| r["key"].as_str().unwrap().to_string()).collect()
    }
    /// A stand-in for the Floor command, which records what it was asked to post.
    pub fn fake_floor(&self) {
        use std::os::unix::fs::PermissionsExt;
        let p = self.0.path().join("floor");
        let body = r#"{"entries":[{"id":41,"project":"p","area":"a","body":"first"},{"id":42,"project":"bakery","area":"data","body":"it happened twice"}]}"#;
        std::fs::write(&p, format!("#!/bin/sh\nif [ \"$2\" = read ]; then echo '{body}'; else echo \"$@\" >> \"$(dirname \"$0\")/posted\"; echo '{{}}'; fi\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

impl Page {
    pub fn raw(&self, req: &str) -> (u16, String) {
        let (code, _, body) = ask(("127.0.0.1", self.1), req);
        (code, body)
    }
    pub fn get(&self, path: &str) -> (u16, String) {
        self.raw(&format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n", self.1))
    }
    pub fn post(&self, path: &str, body: Value) -> (u16, String) {
        let host = format!("127.0.0.1:{}", self.1);
        self.raw(&post(path, &host, &format!("http://{host}"), &body.to_string()))
    }
    /// The token in the link it printed, if it did.
    pub fn link(&self) -> Option<&str> {
        self.2.split_once(&format!("http://127.0.0.1:{}/#setup=", self.1)).map(|(_, t)| t.trim())
    }
    /// What the page does with the link: trade it for the right to set the passphrase.
    pub fn right(&self) -> String {
        let (code, body) = self.post("/setup", json!({ "token": self.link().expect("a link") }));
        assert_eq!(code, 200, "{body}");
        serde_json::from_str::<Value>(&body).unwrap()["token"].as_str().unwrap().to_string()
    }
    /// Set the passphrase from the link, and come back unlocked.
    pub fn choose(&self) -> String {
        let (code, body) = self.post("/choose", json!({ "token": self.right(), "passphrase": PASS }));
        assert_eq!(code, 200, "{body}");
        serde_json::from_str::<Value>(&body).unwrap()["token"].as_str().unwrap().to_string()
    }
    pub fn token(&self, path: &str, pass: &str) -> String {
        let (code, body) = self.post(path, json!({ "passphrase": pass }));
        assert_eq!(code, 200, "{body}");
        serde_json::from_str::<Value>(&body).unwrap()["token"].as_str().unwrap().to_string()
    }
    pub fn decide(&self, b: &Book, token: &str, id: i64, action: &str, more: Value) -> (u16, String) {
        let r = b.show(id);
        let mut body = json!({ "token": token, "id": id, "action": action, "seen": r["last_event"], "why": "because",
            "statement": r["statement"], "prevents": r["prevents"], "stages": r["stages"], "scope": r["scope"] });
        for (k, v) in more.as_object().unwrap() {
            body[k] = v.clone();
        }
        self.post("/decide", body)
    }
}

pub fn post(path: &str, host: &str, origin: &str, body: &str) -> String {
    let n = body.len();
    format!("POST {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {n}\r\n\r\n{body}")
}

/// The code, the headers and the body.
pub fn ask(at: impl ToSocketAddrs, req: &str) -> (u16, String, String) {
    let mut s = TcpStream::connect(at).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    answer(&mut s)
}

pub fn answer(s: &mut TcpStream) -> (u16, String, String) {
    s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    let (head, body) = out.split_once("\r\n\r\n").unwrap_or_else(|| panic!("no whole answer: {out:?}"));
    (head.split(' ').nth(1).unwrap().parse().unwrap(), head.to_string(), body.to_string())
}

pub fn soon(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(10), "{what}: not within 10 seconds");
        std::thread::sleep(Duration::from_millis(20));
    }
}
