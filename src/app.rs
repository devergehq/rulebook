//! Run by the Millryte app: `rulebook serve --from-app`. The app opens the port on both loopback addresses and
//! hands it over, and says the rest in one line of JSON on standard input. When that input ends, so does this.
//! The rules are in Millryte's tool agreement, version 1.
use crate::caller::{self, Caller, Mac};
use crate::millryte::{self, close_on_exec, is_copy_name, safe_mode, Stop, OWN};
use crate::serve::{self, Event, Server, Way};
use crate::store::{Refused, Store};
use serde_json::Value;
use std::io::BufRead;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};
use std::os::fd::{FromRawFd, IntoRawFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::Duration;

const AGREEMENT: i64 = 1;
/// How long the request being answered may still take once it is time to stop.
const FINISH: Duration = Duration::from_secs(3);

/// Why it ends, as the app reads it. It does not try again after 64 or 78.
type Ends = Result<(), (u8, String)>;

struct Start {
    ports: [i32; 2],
    port: u16,
    address: String,
    hostname: Option<String>,
    changes: bool,
    /// The new version on a copy, before an update. It stays without changes whatever it is told.
    trial: bool,
    /// This Mac, if it has the records for others. A request that names no Mac was made here.
    mac: Option<Mac>,
}

pub fn run() -> Ends {
    // Until the store is open there is nothing to finish, so a signal ends it at once.
    unsafe { libc::signal(libc::SIGTERM, leave as *const () as libc::sighandler_t) };
    let Some(first) = line().map_err(|e| (1, e.to_string()))? else { return Ok(()) };
    let wrong = |e: String| (64, e);
    let start = start_line(&first, safe_mode()).map_err(wrong)?;
    let [a, b] = start.ports;
    let v4 = take(a, SocketAddr::from((Ipv4Addr::LOCALHOST, start.port))).map_err(wrong)?;
    let v6 = take(b, SocketAddr::from((Ipv6Addr::LOCALHOST, start.port))).map_err(wrong)?;

    // Every thread started from here leaves SIGTERM to the one that waits for it.
    let set = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };
    let refused = |e: &crate::Error| e.is::<Refused>() || e.is::<Stop>();
    // The app removes the variable, and each request says who made it. One that is there all the same must be right.
    let store = Caller::of_this_command().map_err(crate::Error::from).and_then(|who| {
        who.or_here(millryte::has_the_records_as(start.mac.as_ref())?)?;
        Store::open(Caller::default())
    });
    let store = store.map_err(|e| (if refused(&e) { 78 } else { 1 }, e.to_string()))?;
    let (tx, rx) = channel();
    let stopping = Arc::new(AtomicBool::new(false));
    for l in [v4, v6] {
        serve::listen(l, tx.clone());
    }
    let (t, s) = (tx.clone(), stopping.clone());
    std::thread::spawn(move || {
        while let Ok(Some(l)) = line() {
            if let Ok(v) = serde_json::from_str::<Value>(&l) {
                if start.trial && v.get("changes").is_some() {
                    continue;
                }
                let _ = t.send(Event::Line(v));
            }
        }
        stop(&t, &s)
    });
    let (t, s) = (tx.clone(), stopping.clone());
    std::thread::spawn(move || {
        let mut got = 0;
        unsafe { libc::sigwait(&set, &mut got) };
        stop(&t, &s)
    });
    let way = Way::App { address: start.address, hostname: start.hostname, port: start.port };
    let mut server = Server::new(store, way, start.changes, start.mac);
    server.run(&rx, &tx, &stopping);
    Ok(())
}

extern "C" fn leave(_: libc::c_int) {
    unsafe { libc::_exit(0) }
}

/// No new requests. The one being answered gets a little longer, and then it ends whatever happens.
fn stop(tx: &Sender<Event>, stopping: &AtomicBool) {
    stopping.store(true, Ordering::SeqCst);
    let _ = tx.send(Event::Stop);
    std::thread::sleep(FINISH);
    std::process::exit(0)
}

/// The next line of standard input, or none when it has ended.
fn line() -> std::io::Result<Option<String>> {
    let mut l = Vec::new();
    let n = std::io::stdin().lock().read_until(b'\n', &mut l)?;
    Ok((n > 0).then(|| String::from_utf8_lossy(&l).into_owned()))
}

/// The name and port in an address this tool may have. In safe mode a copy has a name of its own; a trial during
/// an update keeps the tool's name, and changes nothing.
fn accepts(address: &str, safe: bool, changes: bool) -> Option<(&str, u16)> {
    let (name, port) = address.strip_prefix("http://")?.split_once(".localhost:")?;
    let port: u16 = port.parse().ok()?;
    // Written back out, so that `04778` or `+4778` is not taken for the address a browser sends.
    let same = address == format!("http://{name}.localhost:{port}");
    let mine = if name == OWN { !safe || !changes } else { safe && is_copy_name(name) };
    (same && mine).then_some((name, port))
}

fn start_line(l: &str, safe: bool) -> Result<Start, String> {
    let v: Value = serde_json::from_str(l).map_err(|_| "the start line is not JSON")?;
    if v["agreement"] != AGREEMENT {
        return Err(format!("the app uses agreement {}, and this rulebook knows {AGREEMENT}", v["agreement"]));
    }
    let ports: Vec<i32> =
        v["ports"].as_array().into_iter().flatten().filter_map(|p| i32::try_from(p.as_i64()?).ok()).collect();
    let ports = match ports[..] {
        [a, b] if a > 2 && b > 2 && a != b => [a, b],
        _ => return Err("`ports` must be the numbers of two open listeners".into()),
    };
    let address = v["address"].as_str().unwrap_or("").to_string();
    let changes = v["changes"].as_bool().ok_or("`changes` must be true or false")?;
    let (name, port) = accepts(&address, safe, changes).ok_or_else(|| match safe {
        false => format!("`address` must be http://{OWN}.localhost:<port>"),
        true => format!(
            "safe mode: `address` must have a copy's own name, or be http://{OWN}.localhost:<port> without changes"
        ),
    })?;
    let trial = safe && name == OWN;
    let hostname = match &v["hostname"] {
        Value::Null => None,
        _ if safe => return Err("safe mode: `hostname` must be null".into()),
        Value::String(n) => Some(serve::hostname(n).map_err(|e| format!("`hostname`: {e}"))?),
        _ => return Err("`hostname` must be a name or null".into()),
    };
    let mac = match &v["mac"] {
        Value::Null => None,
        m => Some(caller::mac(m).map_err(|e| format!("`mac`: {e}"))?),
    };
    Ok(Start { ports, port, address, hostname, changes, trial, mac })
}

/// Take a listener that was handed over, or say why it is not the one that was meant.
fn take(fd: i32, at: SocketAddr) -> Result<TcpListener, String> {
    // macOS cannot be asked whether a socket is listening. Listening again changes nothing on one that is.
    if unsafe { libc::listen(fd, 128) } != 0 {
        return Err(format!("{fd} is not a listening socket"));
    }
    let l = unsafe { TcpListener::from_raw_fd(fd) };
    if l.local_addr().ok() != Some(at) {
        let found = l.local_addr().map_or("something else".into(), |a| a.to_string());
        let _ = l.into_raw_fd();
        return Err(format!("{fd} listens on {found}, and not on {at}"));
    }
    // Or a program started from here would keep the port after this one has gone.
    close_on_exec(fd, true).map_err(|e| e.to_string())?;
    // The app shares the socket, and with it the mode it left it in.
    l.set_nonblocking(false).map_err(|e| e.to_string())?;
    Ok(l)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    #[test]
    fn a_start_line_is_understood_or_refused() {
        let good = r#"{"agreement":1,"ports":[3,4],"address":"http://rulebook.localhost:4778","hostname":null,"changes":true,"end_sign_ins":false}"#;
        let s = start_line(good, false).unwrap();
        assert_eq!((s.ports, s.port, s.hostname, s.changes), ([3, 4], 4778, None, true));
        let named = good.replace("null", "\"app.rulebook.local\"").replace("}", ",\"new\":1}");
        assert_eq!(start_line(&named, false).unwrap().hostname.as_deref(), Some("app.rulebook.local"));
        let of_a_mac = |mac: &str| start_line(&good.replace("}", &format!(",\"mac\":{mac}}}")), false);
        assert_eq!(s.mac, None);
        assert_eq!(
            of_a_mac(&format!(r#"{{"id":"{}","name":"Tower"}}"#, "c01d".repeat(16))).unwrap().mac.unwrap().name,
            "Tower"
        );
        for bad in [r#"{"name":"Tower"}"#, r#"{"id":"c01d","name":"Tower"}"#, "7", r#""c01d""#] {
            assert!(of_a_mac(bad).is_err(), "{bad}");
        }
        for id in caller::tests::no_ids() {
            assert!(of_a_mac(&format!(r#"{{"id":"{id}","name":"Tower"}}"#)).is_err(), "{id:?}");
        }
        for (from, to) in [
            ("{", ""),
            (":1,", ":2,"),
            ("[3,4]", "[3]"),
            ("[3,4]", "[3,3]"),
            ("[3,4]", "[0,4]"),
            ("[3,4]", "[3,4,5]"),
            ("http:", "https:"),
            ("rulebook.localhost", "floor.localhost"),
            (":4778", ""),
            (":4778", ":04778"),
            (":4778", ":4778/"),
            ("null", "\"127.0.0.1\""),
            ("null", "7"),
            ("true", "1"),
        ] {
            assert!(start_line(&good.replacen(from, to, 1), false).is_err(), "{from} -> {to}");
        }
        assert!(start_line(&named, true).is_err(), "no hostname in safe mode");
        let long = "a".repeat(63);
        let (copies, never) =
            (["dev-1645", "a", &long], ["floor", "review-desk", "drafting-desk", "a.b", "", "Dev", "-a", "a-", "a@b"]);
        for changes in [true, false] {
            let start = |name: &str, safe| {
                let l = good.replace("rulebook.localhost", &format!("{name}.localhost"));
                start_line(&l.replace("true", &changes.to_string()), safe)
            };
            assert!(start(OWN, false).is_ok_and(|s| !s.trial));
            assert_eq!(start(OWN, true).is_ok_and(|s| s.trial), !changes, "a trial changes nothing");
            for name in copies {
                assert!(start(name, true).is_ok_and(|s| !s.trial) && start(name, false).is_err(), "{name}");
            }
            for name in never.into_iter().chain([format!("{long}a").as_str()]) {
                assert!(start(name, true).is_err() && start(name, false).is_err(), "{name}");
            }
        }
    }

    #[test]
    fn a_listener_is_taken_only_if_it_is_the_one_meant() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.set_nonblocking(true).unwrap();
        let (fd, at) = (l.as_raw_fd(), l.local_addr().unwrap());
        close_on_exec(fd, false).unwrap();
        let other = SocketAddr::from((Ipv4Addr::LOCALHOST, at.port() ^ 1));
        assert!(take(fd, other).unwrap_err().contains("not on"));
        assert!(take(9999, at).is_err());
        let wide = TcpListener::bind("0.0.0.0:0").unwrap();
        assert!(take(wide.as_raw_fd(), at).is_err(), "not only this Mac");
        let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        assert!(take(udp.as_raw_fd(), udp.local_addr().unwrap()).is_err());

        let _ = l.into_raw_fd();
        let l = take(fd, at).unwrap();
        let flags = |what| unsafe { libc::fcntl(fd, what) };
        assert_eq!(flags(libc::F_GETFD) & libc::FD_CLOEXEC, libc::FD_CLOEXEC);
        assert_eq!(flags(libc::F_GETFL) & libc::O_NONBLOCK, 0);
        drop(l);
    }
}
