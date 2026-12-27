//! The page where the user reads and decides. Reading is open to this machine. Deciding needs the
//! passphrase, which gives that one browser tab a token until it has been idle for a while. Setting the
//! first passphrase needs a one-time link, which only the Millryte app or a person at a terminal is given.
use crate::caller::{self, From, Mac};
use crate::millryte::now;
use crate::owner::{self, Owner};
use crate::store::{Store, Text};
use crate::{link, millryte, Res};
use serde_json::{json, Value};
use std::io::{IsTerminal, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;

const IDLE: Duration = Duration::from_secs(30 * 60);
/// How long one visitor may take to ask, and again to take the answer. All others wait for it.
const PATIENCE: Duration = Duration::from_secs(2);
/// How long a link given to the app can be opened. One printed for a person may take until `IDLE`.
const LINK: Duration = Duration::from_secs(60);

struct Session {
    token: String,
    owner: Owner,
    /// When, by `now()`.
    used: Duration,
}

/// How this server is run, which decides the names it answers to.
pub enum Way {
    Hand { port: u16, hostname: Option<String> },
    App { address: String, hostname: Option<String>, port: u16 },
}

/// All that can happen, in the order it did. One thread answers, so a request never meets another.
pub enum Event {
    Request(TcpStream),
    /// A later line from the app.
    Line(Value),
    /// This link did not reach the app.
    Unsent(String),
    Stop,
}

pub struct Server {
    store: Store,
    session: Option<Session>,
    /// Each `Host` it answers to, with the `Origin` that may change things there.
    names: Vec<(String, String)>,
    /// Run by the app, the shared names of this Mac only lead to the tool's own address.
    moved: Option<([String; 3], String)>,
    /// Where a link points, without the last slash.
    base: String,
    changes: bool,
    /// The one-time link's token, and when it stops working.
    link: Option<(String, Duration)>,
    /// The page that came by that link, and may set the passphrase.
    setup: Option<(String, Duration)>,
    last_use: Option<String>,
    unsent: bool,
    /// This Mac, if the app said that it has the records for others. Otherwise `mac.json` is asked.
    mac: Option<Mac>,
}

pub fn run(store: Store, port: u16, name: Option<String>) -> Res<()> {
    let of_a_copy = |n: &String| n.strip_suffix(".localhost").is_some_and(millryte::is_copy_name);
    if millryte::safe_mode() && name.as_ref().is_some_and(|n| !of_a_copy(n)) {
        return Err("safe mode: --hostname takes only <name>.localhost, and not the name of a real tool".into());
    }
    let l = TcpListener::bind(("127.0.0.1", port))?;
    let port = l.local_addr()?.port();
    println!("The rulebook is at http://127.0.0.1:{port}");
    if let Some(n) = &name {
        println!("and, through the local proxy, https://{n}");
    }
    let mut server = Server::new(store, Way::Hand { port, hostname: name }, true, None);
    if std::io::stdout().is_terminal() && owner::exists(&server.store.db)?.is_none() {
        println!(
            "Choose your passphrase with this link. It works once, in the next 30 minutes: {}",
            server.link(IDLE)?
        );
    }
    std::io::stdout().flush()?;
    let (tx, rx) = channel();
    listen(l, tx.clone());
    server.run(&rx, &tx, &AtomicBool::new(false));
    Ok(())
}

/// Passes on every connection. The app may hold the same socket, and change its mode.
pub fn listen(l: TcpListener, tx: Sender<Event>) {
    listen_with(l, tx, TcpListener::accept);
}

type Accept = fn(&TcpListener) -> std::io::Result<(TcpStream, SocketAddr)>;

fn listen_with(l: TcpListener, tx: Sender<Event>, accept: Accept) {
    std::thread::spawn(move || loop {
        // On a Mac, std's accept panics when a dead connection comes with no address. Uncaught, that would end
        // this thread, and nobody would answer here again. The connection itself is closed on the way.
        match std::panic::catch_unwind(AssertUnwindSafe(|| accept(&l))) {
            Ok(Ok((c, _))) => {
                if tx.send(Event::Request(c)).is_err() {
                    return;
                }
            }
            _ => {
                std::thread::sleep(Duration::from_millis(20));
                let _ = l.set_nonblocking(false);
            }
        }
    });
}

/// One exact name to answer to as well as the address. Not a URL, a port or a wildcard, and
/// not `localhost` or an IP address: those are this server itself, which does not speak https.
pub fn hostname(raw: &str) -> Result<String, String> {
    let label = |l: &str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    let name = raw.to_ascii_lowercase();
    // No real name ends in a number, so this refuses 127.0.0.1 and short forms like 127.1.
    let numeric = |l: &str| l.chars().all(|c| c.is_ascii_digit()) || l.starts_with("0x");
    let is_address = name.rsplit('.').next().is_some_and(numeric);
    if name.len() <= 253 && name != "localhost" && !is_address && name.split('.').all(label) {
        Ok(name)
    } else {
        Err("give one plain name, such as app.example.local".into())
    }
}

fn request(c: &mut TcpStream) -> String {
    let mut all = Vec::new();
    let mut buf = [0u8; 4096];
    let until = now() + PATIENCE;
    while all.len() < 64 * 1024 {
        let Some(wait) = until.checked_sub(now()).filter(|w| !w.is_zero()) else { break };
        let _ = c.set_read_timeout(Some(wait));
        let Ok(n) = c.read(&mut buf) else { break };
        if n == 0 {
            break;
        }
        all.extend_from_slice(&buf[..n]);
        if let Some(at) = all.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&all[..at]).into_owned();
            let want = header(&head, "content-length").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
            if all.len() - at - 4 >= want {
                break;
            }
        }
    }
    String::from_utf8_lossy(&all).into_owned()
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim()))
}

/// The header in which Millryte says who asks, if it is there. Once, or it is not clear which one counts. A name with
/// a space before the colon is the same name: other programs may read it as that.
fn told(head: &str) -> Result<Option<From>, String> {
    let named = head.lines().skip(1).filter_map(|l| l.split_once(':'));
    let mut all = named.filter(|(k, _)| k.trim().eq_ignore_ascii_case(caller::HEADER));
    match (all.next(), all.next()) {
        (None, _) => Ok(None),
        (Some((_, v)), None) => From::read(v.trim()).map(Some),
        _ => Err("it is said twice".into()),
    }
}

fn no_right(f: &From, tower: Option<&Mac>) -> String {
    let tower = tower.map_or("the Mac with the rulebook", |m| &m.name);
    format!("{} may not decide about rules. The right to sign off is switched on in Millryte on {tower}.", f.mac.name)
}

struct Answer {
    code: &'static str,
    kind: &'static str,
    more: String,
    body: String,
}

fn plain(code: &'static str, body: &str) -> Answer {
    Answer { code, kind: "text/plain; charset=utf-8", more: String::new(), body: body.into() }
}

fn out(r: Res<Value>) -> Answer {
    match r {
        Ok(v) => Answer { code: "200 OK", kind: "application/json", more: String::new(), body: v.to_string() },
        Err(e) => plain("400 Bad Request", &e.to_string()),
    }
}

impl Answer {
    fn write(&self, c: &mut TcpStream) {
        let Self { code, kind, more, body } = self;
        let about = match body.len() {
            0 => String::new(),
            n => format!("Content-Type: {kind}\r\nContent-Length: {n}\r\n"),
        };
        let all = format!(
            "HTTP/1.1 {code}\r\n{about}{more}Cache-Control: no-store\r\n\
             X-Frame-Options: DENY\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}"
        );
        let (mut left, until) = (all.as_bytes(), now() + PATIENCE);
        while let Some(wait) = until.checked_sub(now()).filter(|w| !w.is_zero() && !left.is_empty()) {
            let _ = c.set_write_timeout(Some(wait));
            match c.write(left) {
                Ok(n) if n > 0 => left = &left[n..],
                _ => return,
            }
        }
    }
}

impl Server {
    pub fn new(store: Store, way: Way, changes: bool, mac: Option<Mac>) -> Self {
        let at = |p: u16| ["127.0.0.1", "localhost", "[::1]"].map(|h| format!("{h}:{p}"));
        let http = |h: &str| (h.to_string(), format!("http://{h}"));
        let (mut names, moved, mut base, hostname) = match way {
            Way::Hand { port, hostname } => {
                let names: Vec<_> = at(port)[..2].iter().map(|h| http(h)).collect();
                let base = names[0].1.clone();
                (names, None, base, hostname)
            }
            Way::App { address, hostname, port } => {
                let own = http(address.trim_start_matches("http://"));
                (vec![own], Some((at(port), address.clone())), address, hostname)
            }
        };
        if let Some(n) = hostname {
            // By hand, the name depends on a proxy that may not be there.
            if moved.is_some() {
                base = format!("https://{n}");
            }
            names.push((n.clone(), format!("https://{n}")));
        }
        let (session, link, setup) = (None, None, None);
        let s = Self { store, session, names, moved, base, changes, link, setup, last_use: None, unsent: false, mac };
        s.note_ours();
        s
    }

    /// Until it is told to stop, or nothing can reach it any more.
    pub fn run(&mut self, rx: &Receiver<Event>, tx: &Sender<Event>, stopping: &AtomicBool) {
        for e in rx {
            if stopping.load(Ordering::SeqCst) {
                return;
            }
            match e {
                Event::Request(mut c) => {
                    // On macOS a connection copies the listener's mode, and then the time limit does nothing.
                    let _ = c.set_nonblocking(false);
                    let req = request(&mut c);
                    self.answer(&req).write(&mut c);
                }
                Event::Line(v) => self.line(&v, tx),
                Event::Unsent(link) => {
                    if self.link.as_ref().is_some_and(|(t, _)| link.ends_with(t.as_str())) {
                        self.link = None;
                    }
                }
                Event::Stop => return,
            }
        }
    }

    fn line(&mut self, v: &Value, tx: &Sender<Event>) {
        if let Some(on) = v["changes"].as_bool() {
            self.changes = on;
            self.note_ours();
        }
        let Some(ticket) = v["open"].as_str() else { return };
        if millryte::safe_mode() {
            return eprintln!("rulebook: safe mode: no link is sent to the app");
        }
        match self.link_for_the_app() {
            Err(e) => eprintln!("rulebook: no link was made: {e}"),
            // Waiting for the app must not hold up the pages.
            Ok(link) => {
                let (ticket, tx) = (ticket.to_string(), tx.clone());
                std::thread::spawn(move || {
                    if let Err(e) = link::send(&ticket, &link) {
                        eprintln!("rulebook: the link was not sent: {e}");
                        let _ = tx.send(Event::Unsent(link));
                    }
                });
            }
        }
    }

    /// Once there is a passphrase the page needs nothing else, so the link is only its address.
    fn link_for_the_app(&mut self) -> Res<String> {
        match owner::exists(&self.store.db)? {
            Some(_) => Ok(format!("{}/", self.base)),
            None => self.link(LINK),
        }
    }

    /// A new link to set the passphrase with. An older one stops working.
    fn link(&mut self, lasts: Duration) -> Res<String> {
        let token = owner::hex(&owner::random()?);
        self.link = Some((token.clone(), now() + lasts));
        Ok(format!("{}/#setup={token}", self.base))
    }

    fn answer(&mut self, req: &str) -> Answer {
        // Cut off, and what is missing can be the header that says who asks.
        let Some((head, body)) = req.split_once("\r\n\r\n") else {
            return plain("400 Bad Request", "the request did not arrive whole. Nothing was done");
        };
        let asked = head.lines().next().unwrap_or("").rsplit_once(' ').map_or("", |l| l.0);
        let host = header(head, "host").unwrap_or("");
        if let Some((_, to)) = self.moved.as_ref().filter(|(m, _)| m.iter().any(|m| m == host)) {
            let path = asked.strip_prefix("GET ").filter(|p| p.starts_with('/') && !p.contains(char::is_control));
            return match path {
                Some(p) => Answer {
                    more: format!("Location: {to}{p}\r\n"),
                    ..plain("307 Temporary Redirect", "the rulebook has its own address")
                },
                None => plain("403 Forbidden", "use the rulebook's own address"),
            };
        }
        // Another site must neither read this through a name pointed at this machine nor post to it.
        let Some((_, origin)) = self.names.iter().find(|(h, _)| h == host) else {
            return plain("403 Forbidden", "open this at its own address, or at the name given to serve --hostname");
        };
        // Who asks. Without a word it is someone at this Mac. A word that cannot be read is never taken for none.
        let unclear =
            |e: String| plain("400 Bad Request", &format!("it is not clear which Mac asks: {e}. Nothing was done"));
        let told = match told(head) {
            Ok(told) => told,
            Err(e) => return unclear(e),
        };
        let ours = match self.records() {
            // Only the file is held against it. A trial of a copy knows this Mac from its start line alone.
            Ok(ours) => match told.as_ref().zip(ours.as_ref()).map_or(Ok(()), |(f, m)| f.fits(m)) {
                Ok(()) => self.this_mac(ours),
                Err(e) => return unclear(e),
            },
            Err(_) if asked == "GET /health" => return self.health(),
            Err(e) => return plain("503 Service Unavailable", &e.to_string()),
        };
        let from = told.or_else(|| ours.clone().map(From::here));
        self.note(from.as_ref());
        let refused = from.as_ref().filter(|f| !f.may_sign_off()).map(|f| no_right(f, ours.as_ref()));
        match asked {
            "GET /" => Answer { kind: "text/html; charset=utf-8", ..plain("200 OK", include_str!("page.html")) },
            "GET /rules" => out(wall(&self.store).map(|mut v| {
                let token = header(head, "x-rulebook-unlock").unwrap_or("");
                v["unlocked"] = json!(refused.is_none() && self.unlocked(token));
                if let Some(why) = refused {
                    v["may_not_decide"] = json!(why);
                }
                v
            })),
            "GET /health" => self.health(),
            l if l.starts_with("POST ") => {
                if header(head, "origin") != Some(origin) {
                    return plain("403 Forbidden", "use the page");
                }
                let kind = header(head, "content-type").unwrap_or("").split(';').next().unwrap_or("").trim();
                if !kind.eq_ignore_ascii_case("application/json") {
                    return plain("415 Unsupported Media Type", "send JSON");
                }
                let path = &l[5..];
                // All that decides, and all that leads to it. Saying that the page is in use is the one exception, so
                // that something added later is closed until it is let through here.
                if let Some(why) = refused.filter(|_| path != "/use") {
                    return plain("403 Forbidden", &why);
                }
                match serde_json::from_str(body) {
                    Ok(data) => self.post(path, &data, from.as_ref()),
                    Err(_) => plain("400 Bad Request", "that is not JSON"),
                }
            }
            _ => plain("404 Not Found", "not here"),
        }
    }

    /// Which Macs there are, for the names in the record. Not while an update may put the store back. If it does not
    /// work, reading goes on, and a decision that needs it is refused by the store.
    fn note(&self, from: Option<&From>) {
        if let Some(f) = from.filter(|_| self.changes) {
            if let Err(e) = self.store.meet(&f.mac, f.here) {
                eprintln!("rulebook: the name of {} was not kept: {e}", f.mac.name);
            }
        }
    }

    fn note_ours(&self) {
        // On a joined Mac each request says why it is refused.
        self.note(self.ours().ok().flatten().map(From::here).as_ref());
    }

    /// This Mac, if it has the records for others. An error if it is joined to one that has.
    fn ours(&self) -> Result<Option<Mac>, millryte::Stop> {
        Ok(self.this_mac(self.records()?))
    }

    /// The file first: it is read each time, and a name can have changed since the app started this.
    fn this_mac(&self, file: Option<Mac>) -> Option<Mac> {
        file.or_else(|| self.mac.clone())
    }

    fn records(&self) -> Result<Option<Mac>, millryte::Stop> {
        millryte::has_the_records_as(self.mac.as_ref())
    }

    /// For the page that asks with its own token, and no other. Asking is not use, so it still locks when idle.
    fn unlocked(&self, token: &str) -> bool {
        self.session.as_ref().is_some_and(|s| s.token == token && now() - s.used <= IDLE)
    }

    fn post(&mut self, path: &str, data: &Value, from: Option<&From>) -> Answer {
        if self.session.as_ref().is_some_and(|s| now() - s.used > IDLE) {
            self.session = None;
        }
        if self.setup.as_ref().is_some_and(|(_, used)| now() - *used > IDLE) {
            self.setup = None;
        }
        let token = data["token"].as_str().unwrap_or("");
        match path {
            // These write to the store, which an update may be about to put back.
            "/choose" | "/decide" if !self.changes => Answer {
                more: "Retry-After: 5\r\n".into(),
                ..plain("503 Service Unavailable", "updating, try again in a moment")
            },
            "/use" => {
                let Some(unsent) = data["unsent"].as_bool() else {
                    return plain("400 Bad Request", "`unsent` must be true or false");
                };
                let time = "SELECT strftime('%Y-%m-%dT%H:%M:%SZ','now')";
                self.last_use = self.store.db.query_row(time, [], |r| r.get(0)).ok();
                self.unsent = unsent;
                plain("204 No Content", "")
            }
            // The link gives one page the right to set the passphrase, and is then worth nothing. So a link
            // left in a browser's history cannot be used, and the person can take longer than it lasts.
            "/setup" => {
                if !self.link.as_ref().is_some_and(|(t, until)| t == token && now() < *until) {
                    return plain("403 Forbidden", "this link has been used, or is too old");
                }
                self.link = None;
                out(owner::random().map(|r| {
                    let token = owner::hex(&r);
                    self.setup = Some((token.clone(), now()));
                    json!({ "token": token })
                }))
            }
            "/choose" => {
                let Some(s) = self.setup.as_mut().filter(|s| s.0 == token) else {
                    return plain("403 Forbidden", "a passphrase is set from the one-time link only");
                };
                s.1 = now();
                out(owner::choose(&self.store.db, pass(data)).and_then(|o| {
                    (self.setup, self.link) = (None, None);
                    open(&mut self.session, o)
                }))
            }
            "/unlock" => out(owner::unlock(&self.store.db, pass(data)).and_then(|o| open(&mut self.session, o))),
            "/decide" => {
                let Some(s) = self.session.as_mut().filter(|s| s.token == token) else {
                    return plain("401 Unauthorized", "enter your passphrase first");
                };
                s.used = now();
                let t = |k: &str| data[k].as_str().unwrap_or("").to_string();
                let stages = data["stages"].as_array().into_iter().flatten();
                let text = Text {
                    statement: t("statement"),
                    prevents: t("prevents"),
                    stages: stages.filter_map(|v| v.as_str().map(str::to_string)).collect(),
                    scope: t("scope"),
                };
                let n = |k: &str| data[k].as_i64().unwrap_or(0);
                out(self.store.decide(&s.owner, from, n("id"), &t("action"), &text, &t("why"), n("seen")))
            }
            _ => plain("404 Not Found", "not here"),
        }
    }

    /// For the app. Read from the store each time, and free of anything a person or an agent wrote.
    fn health(&self) -> Answer {
        let mut v = json!({ "agreement": 1, "tool": "rulebook", "version": env!("CARGO_PKG_VERSION"), "status": "ok",
            "pid": std::process::id(), "safe_mode": millryte::safe_mode(), "changes": self.changes,
            "last_use": self.last_use, "unsent": self.unsent });
        let here = self.records().map_err(crate::Error::from);
        match here.and_then(|_| self.store.health()).and_then(|s| Ok((s, owner::set_at(&self.store.db)?))) {
            Ok((store, set_at)) => {
                v["store"] = store;
                v["passphrase_set_at"] = json!(set_at);
                // The records are not moved to another Mac before this is known, or old rows would show that one.
                if let Ok(Some(_)) = self.ours() {
                    v["old_rows_mac"] = json!(self.store.first_mac().unwrap_or_default());
                }
                out(Ok(v))
            }
            Err(e) => {
                v["status"] = json!("failing");
                v["error"] = json!(format!("The store cannot be read: {e}."));
                Answer { code: "503 Service Unavailable", ..out(Ok(v)) }
            }
        }
    }
}

fn pass(v: &Value) -> &str {
    v["passphrase"].as_str().unwrap_or("")
}

fn open(session: &mut Option<Session>, owner: Owner) -> Res<Value> {
    let token = owner::hex(&owner::random()?);
    *session = Some(Session { token: token.clone(), owner, used: now() });
    Ok(json!({ "token": token }))
}

fn wall(store: &Store) -> Res<Value> {
    Ok(json!({ "rules": store.all()?, "passphrase_chosen": owner::exists(&store.db)? }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::millryte::time_passes;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn the_link_the_right_and_the_unlock_do_not_last() {
        const SEC: Duration = Duration::from_secs(1);
        let d = tempfile::tempdir().unwrap();
        let way = |hostname: Option<&str>| Way::App {
            address: "http://rulebook.localhost:4778".into(),
            hostname: hostname.map(str::to_string),
            port: 4778,
        };
        let mut s = Server::new(Store::at(&d.path().join("r.db")).unwrap(), way(None), true, None);
        let token = |link: String| link.strip_prefix("http://rulebook.localhost:4778/#setup=").unwrap().to_string();
        let trade = |s: &mut Server, t: &str| {
            let a = s.post("/setup", &json!({ "token": t }), None);
            (a.code == "200 OK").then(|| serde_json::from_str::<Value>(&a.body).unwrap()["token"].clone())
        };
        let choose = |s: &mut Server, right: &Value| {
            s.post("/choose", &json!({ "token": right, "passphrase": "correct horse battery" }), None).code
        };

        let old = token(s.link_for_the_app().unwrap());
        time_passes(LINK);
        assert!(trade(&mut s, &old).is_none(), "too old");

        let (first, second) = (token(s.link_for_the_app().unwrap()), token(s.link_for_the_app().unwrap()));
        assert!(trade(&mut s, &first).is_none(), "a newer link ends an older one");
        let right = trade(&mut s, &second).unwrap();
        assert_ne!(right, json!(second));
        time_passes(IDLE + SEC);
        assert_eq!(choose(&mut s, &right), "403 Forbidden", "left too long");

        let t = token(s.link_for_the_app().unwrap());
        time_passes(LINK - SEC);
        let right = trade(&mut s, &t).expect("not too old yet");
        time_passes(IDLE - SEC);
        let spare = token(s.link_for_the_app().unwrap());
        assert_eq!(choose(&mut s, &json!("a guess")), "403 Forbidden", "while a right is out");
        assert_eq!(choose(&mut s, &right), "200 OK", "still in time");
        let session = json!({ "token": s.session.as_ref().unwrap().token });
        for _ in 0..2 {
            time_passes(IDLE - SEC);
            assert_eq!(s.post("/decide", &session, None).code, "400 Bad Request", "let through: there is no such rule");
        }
        time_passes(IDLE + SEC);
        assert_eq!(s.post("/decide", &session, None).code, "401 Unauthorized", "left too long");
        assert!(trade(&mut s, &spare).is_none(), "a passphrase ends every other link");
        assert_eq!(choose(&mut s, &right), "403 Forbidden");
        assert_eq!(s.link_for_the_app().unwrap(), "http://rulebook.localhost:4778/");
        assert!(s.link.is_none(), "and no token is made");

        let named = Store::at(&d.path().join("other.db")).unwrap();
        let mut s = Server::new(named, way(Some("app.rulebook.local")), true, None);
        assert!(s.link_for_the_app().unwrap().starts_with("https://app.rulebook.local/#setup="));
    }

    #[test]
    fn a_page_learns_that_it_is_locked_and_asking_does_not_keep_it_unlocked() {
        let d = tempfile::tempdir().unwrap();
        let mut s =
            Server::new(Store::at(&d.path().join("r.db")).unwrap(), Way::Hand { port: 1, hostname: None }, true, None);
        let ask = |s: &mut Server, more: &str| {
            let a = s.answer(&format!("GET /rules HTTP/1.1\r\nHost: 127.0.0.1:1{more}\r\n\r\n"));
            serde_json::from_str::<Value>(&a.body).unwrap()["unlocked"].clone()
        };
        assert_eq!(ask(&mut s, "\r\nX-Rulebook-Unlock: "), false, "nobody has unlocked");
        let link = s.link(LINK).unwrap();
        let right = s.post("/setup", &json!({ "token": link.split_once("#setup=").unwrap().1 }), None).body;
        let right = serde_json::from_str::<Value>(&right).unwrap()["token"].clone();
        s.post("/choose", &json!({ "token": right, "passphrase": "correct horse battery" }), None);
        let mine = format!("\r\nX-Rulebook-Unlock: {}", s.session.as_ref().unwrap().token);
        for _ in 0..2 {
            assert_eq!(ask(&mut s, &mine), true);
            assert_eq!(ask(&mut s, ""), false, "a page without the token is told nothing");
            assert_eq!(ask(&mut s, "\r\nX-Rulebook-Unlock: a guess"), false);
            time_passes(IDLE / 2);
        }
        time_passes(Duration::from_secs(1));
        assert_eq!(ask(&mut s, &mine), false, "idle for too long, whatever was asked in between");
    }

    #[test]
    fn a_link_that_did_not_reach_the_app_stops_working() {
        let d = tempfile::tempdir().unwrap();
        let way = Way::Hand { port: 1, hostname: None };
        let mut s = Server::new(Store::at(&d.path().join("r.db")).unwrap(), way, true, None);
        let (old, new) = (s.link(LINK).unwrap(), s.link(LINK).unwrap());
        let (tx, rx) = channel();
        for (link, left) in [(old, true), (new, false)] {
            tx.send(Event::Unsent(link)).unwrap();
            tx.send(Event::Stop).unwrap();
            s.run(&rx, &tx, &AtomicBool::new(false));
            assert_eq!(s.link.is_some(), left);
        }
    }

    #[test]
    fn a_dead_connection_does_not_end_the_listening() {
        static SEEN: AtomicUsize = AtomicUsize::new(0);
        // What std does with a connection that has no address. A test cannot make macOS hand one over.
        fn accept(l: &TcpListener) -> std::io::Result<(TcpStream, SocketAddr)> {
            let got = l.accept();
            assert!(SEEN.fetch_add(1, Ordering::SeqCst) > 0, "the first connection is a dead one");
            got
        }
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        let (tx, rx) = channel();
        listen_with(l, tx.clone(), accept);
        let visit = std::thread::spawn(move || {
            let ask = || {
                let mut c = TcpStream::connect(at)?;
                c.set_read_timeout(Some(Duration::from_secs(5)))?;
                write!(c, "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n", at.port())?;
                let mut answer = String::new();
                c.read_to_string(&mut answer).map(|_| answer)
            };
            let answers = [ask(), ask()];
            let _ = tx.send(Event::Stop);
            (answers, tx)
        });
        let d = tempfile::tempdir().unwrap();
        let way = Way::Hand { port: at.port(), hostname: None };
        let mut s = Server::new(Store::at(&d.path().join("r.db")).unwrap(), way, true, None);
        s.run(&rx, &channel().0, &AtomicBool::new(false));
        let ([dead, next], _tx) = visit.join().unwrap();
        assert!(!dead.is_ok_and(|a| a.contains("200 OK")), "closed without an answer");
        assert!(next.expect("somebody still listens").starts_with("HTTP/1.1 200 OK"));
    }

    #[test]
    fn a_hostname_is_one_plain_name() {
        assert_eq!(hostname("App.Rulebook.local").unwrap(), "app.rulebook.local");
        for bad in [
            "",
            "https://a.local",
            "a.local:80",
            "*.local",
            "a..local",
            "-a.local",
            "localhost",
            "127.0.0.1",
            "127.1",
            "0x7f.0x1",
            "::1",
        ] {
            assert!(hostname(bad).is_err(), "{bad:?}");
        }
        let label = "a".repeat(63);
        assert!(hostname(&format!("{label}.local")).is_ok());
        assert!(hostname(&format!("{label}a.local")).is_err());
        assert!(hostname(&[label.as_str(); 4].join(".")).is_err());
    }
}
