//! Hand a link to the Millryte app and to nothing else. The app holds a service that macOS looks after, and
//! macOS checks that whoever answers there is signed as the app.
//!
//! macOS checks the messages this program *receives*, not the ones it sends. So the first message says only
//! hello, and the link is the reply to an answer that has been checked.

/// Built in, and never taken from the start line or the environment: an agent can choose those.
const SERVICE: &str = "au.com.deverge.millryte.links";
/// Apple's own chain, a Developer ID certificate (the two numbered fields), this company, this one program.
const THE_APP: &str = "anchor apple generic and identifier \"au.com.deverge.millryte\" \
    and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
    and certificate leaf[field.1.2.840.113635.100.6.1.13] exists \
    and certificate leaf[subject.OU] = \"X5QKPRCC72\"";

/// `ticket` is the app's own word for this one request. Says why when the link was not handed over.
pub fn send(ticket: &str, link: &str) -> Result<(), String> {
    xpc::send(SERVICE, THE_APP, ticket, link)
}

#[cfg(not(target_os = "macos"))]
mod xpc {
    pub fn send(_: &str, _: &str, _: &str, _: &str) -> Result<(), String> {
        Err("the app runs on macOS only".into())
    }
}

#[cfg(target_os = "macos")]
mod xpc {
    use block2::{Block, RcBlock};
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::ptr::null_mut;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    /// From the first message until the connection is closed, whether or not the link was asked for.
    const OPEN: Duration = Duration::from_secs(5);

    pub type Obj = *mut c_void;

    extern "C" {
        static _xpc_type_dictionary: c_void;
        static _xpc_error_connection_interrupted: c_void;
        static _xpc_error_connection_invalid: c_void;
        static _xpc_error_peer_code_signing_requirement: c_void;
        pub fn xpc_connection_create_mach_service(name: *const c_char, queue: Obj, flags: u64) -> Obj;
        fn xpc_connection_set_peer_code_signing_requirement(c: Obj, requirement: *const c_char) -> c_int;
        pub fn xpc_connection_set_event_handler(c: Obj, handler: &Block<dyn Fn(Obj)>);
        pub fn xpc_connection_resume(c: Obj);
        fn xpc_connection_cancel(c: Obj);
        pub fn xpc_connection_send_message(c: Obj, message: Obj);
        fn xpc_connection_send_barrier(c: Obj, barrier: &Block<dyn Fn()>);
        fn xpc_get_type(o: Obj) -> *const c_void;
        fn xpc_release(o: Obj);
        fn xpc_dictionary_create(keys: *const c_void, values: *const c_void, n: usize) -> Obj;
        fn xpc_dictionary_create_reply(o: Obj) -> Obj;
        fn xpc_dictionary_set_string(o: Obj, key: *const c_char, value: *const c_char);
        fn xpc_dictionary_get_string(o: Obj, key: *const c_char) -> *const c_char;
    }

    pub fn cs(s: &str) -> CString {
        CString::new(s.replace('\0', "")).unwrap_or_default()
    }

    pub fn is_dictionary(o: Obj) -> bool {
        unsafe { std::ptr::eq(xpc_get_type(o), &raw const _xpc_type_dictionary) }
    }

    pub fn dictionary(pairs: &[(&str, &str)]) -> Obj {
        let d = unsafe { xpc_dictionary_create(std::ptr::null(), std::ptr::null(), 0) };
        pairs.iter().for_each(|(k, v)| set(d, k, v));
        d
    }

    fn set(d: Obj, key: &str, value: &str) {
        unsafe { xpc_dictionary_set_string(d, cs(key).as_ptr(), cs(value).as_ptr()) }
    }

    pub fn text(d: Obj, key: &str) -> Option<String> {
        let p = unsafe { xpc_dictionary_get_string(d, cs(key).as_ptr()) };
        (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
    }

    pub fn send(service: &str, requirement: &str, ticket: &str, link: &str) -> Result<(), String> {
        let (tx, rx) = channel();
        unsafe {
            let c = xpc_connection_create_mach_service(cs(service).as_ptr(), null_mut(), 0);
            // Before anything is sent or received.
            if xpc_connection_set_peer_code_signing_requirement(c, cs(requirement).as_ptr()) != 0 {
                return Err("the check on the app is not one macOS understands".into());
            }
            let (conn, ticket_, link) = (c as usize, ticket.to_string(), link.to_string());
            let handler = RcBlock::new(move |m: Obj| {
                if is_dictionary(m) {
                    // Only messages from a program that meets the requirement get this far.
                    if text(m, "want").as_deref() != Some(ticket_.as_str()) {
                        return;
                    }
                    let r = xpc_dictionary_create_reply(m);
                    if r.is_null() {
                        return;
                    }
                    set(r, "link", &link);
                    xpc_connection_send_message(conn as Obj, r);
                    xpc_release(r);
                    let tx = tx.clone();
                    let sent = RcBlock::new(move || {
                        let _ = tx.send(Ok(()));
                    });
                    xpc_connection_send_barrier(conn as Obj, &sent);
                } else if std::ptr::eq(m, &raw const _xpc_error_peer_code_signing_requirement) {
                    let _ = tx.send(Err("what answered is not the Millryte app"));
                } else if std::ptr::eq(m, &raw const _xpc_error_connection_invalid) {
                    let _ = tx.send(Err("the Millryte app is not there"));
                } else if std::ptr::eq(m, &raw const _xpc_error_connection_interrupted) {
                    let _ = tx.send(Err("the Millryte app ended"));
                }
            });
            xpc_connection_set_event_handler(c, &handler);
            xpc_connection_resume(c);
            let hello = dictionary(&[("ticket", ticket), ("tool", "rulebook")]);
            xpc_connection_send_message(c, hello);
            xpc_release(hello);
            let start = Instant::now();
            let end = rx.recv_timeout(OPEN).unwrap_or(Err("the Millryte app did not ask for it"));
            if end.is_ok() {
                // Sent is not received. Closed now, the app may hear of that before it has read the link.
                std::thread::sleep(OPEN.saturating_sub(start.elapsed()));
            }
            // The only place that closes it. In the handler it could still be sending the first message.
            xpc_connection_cancel(c);
            xpc_release(c);
            end.map_err(str::to_string)
        }
    }
}

/// With a real service: a temporary launchd job with a name of its own, removed at the end. It needs a
/// "Developer ID Application" identity in the keychain, so it runs only when asked for:
/// `cargo test -- --ignored link`
#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::xpc::*;
    use block2::RcBlock;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::ptr::null_mut;
    use std::time::{Duration, Instant};

    const APP: &str = "proof.rulebook.app";
    const LINK: &str = "http://rulebook.localhost:4778/#setup=THE-SECRET";

    extern "C" {
        fn xpc_retain(o: Obj) -> Obj;
        fn xpc_connection_send_message_with_reply(c: Obj, m: Obj, queue: Obj, h: &block2::Block<dyn Fn(Obj)>);
    }

    /// Not a test by itself: the job runs this one in a signed copy of the test program. It asks everyone who
    /// says hello for their link, and writes down all it is sent.
    #[test]
    #[ignore = "played by the job that the next test starts"]
    fn link_receiver() {
        let (Ok(service), Ok(log)) = (std::env::var("LINK_SERVICE"), std::env::var("LINK_LOG")) else { return };
        let note = move |s: &str| {
            let mut f = std::fs::OpenOptions::new().append(true).create(true).open(&log).unwrap();
            writeln!(f, "{s}").unwrap();
        };
        unsafe {
            let l = xpc_connection_create_mach_service(cs(&service).as_ptr(), null_mut(), 1);
            let accept = RcBlock::new(move |peer: Obj| {
                let (peer, note) = (xpc_retain(peer) as usize, note.clone());
                let hello = std::cell::RefCell::new(None);
                let handler = RcBlock::new(move |m: Obj| {
                    if !is_dictionary(m) {
                        if let Some((ticket, at)) = hello.take() {
                            let at: Instant = at;
                            note(&format!("closed {ticket} after {} ms", at.elapsed().as_millis()));
                        }
                        return;
                    }
                    let ticket = text(m, "ticket").unwrap_or_default();
                    hello.replace(Some((ticket.clone(), Instant::now())));
                    let (tool, early) = (text(m, "tool").unwrap_or_default(), text(m, "link"));
                    note(&format!("hello {ticket} {tool} {early:?}"));
                    let want = if ticket == "another" { "not this one" } else { &ticket };
                    let note = note.clone();
                    let answer = RcBlock::new(move |r: Obj| {
                        if is_dictionary(r) {
                            note(&format!("got {:?}", text(r, "link")));
                        }
                    });
                    xpc_connection_send_message_with_reply(
                        peer as Obj,
                        dictionary(&[("want", want)]),
                        null_mut(),
                        &answer,
                    );
                });
                xpc_connection_set_event_handler(peer as Obj, &handler);
                xpc_connection_resume(peer as Obj);
            });
            xpc_connection_set_event_handler(l, &accept);
            xpc_connection_resume(l);
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    fn run(program: &str, args: &[&str]) -> String {
        let o = Command::new(program).args(args).output().unwrap();
        String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned()
    }

    struct Job(String, PathBuf);

    impl Job {
        fn new(dir: &Path, name: &str, identity: &str, identifier: &str) -> Self {
            let label = format!("proof.rulebook.{}.{name}", std::process::id());
            let (exe, log, plist) =
                (dir.join(name), dir.join(format!("{name}.log")), dir.join(format!("{name}.plist")));
            std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
            let said = run(
                "/usr/bin/codesign",
                &[
                    "--force",
                    "--sign",
                    identity,
                    "--identifier",
                    identifier,
                    "--options",
                    "runtime",
                    "--timestamp=none",
                    exe.to_str().unwrap(),
                ],
            );
            assert!(!said.contains("error"), "{said}");
            // The first start of a new program can take macOS longer than the app would be given. It does nothing.
            run(exe.to_str().unwrap(), &["--exact", "link::tests::link_receiver", "--ignored"]);
            let text = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>Label</key><string>{label}</string>
<key>ProgramArguments</key><array><string>{}</string><string>--exact</string><string>link::tests::link_receiver</string><string>--ignored</string></array>
<key>EnvironmentVariables</key><dict><key>LINK_SERVICE</key><string>{label}</string><key>LINK_LOG</key><string>{}</string></dict>
<key>MachServices</key><dict><key>{label}</key><true/></dict></dict></plist>"#,
                exe.display(),
                log.display()
            );
            std::fs::write(&plist, text).unwrap();
            let said = run("/bin/launchctl", &["bootstrap", &domain(), plist.to_str().unwrap()]);
            assert!(said.is_empty(), "{said}");
            Job(label, log)
        }
        fn heard(&self) -> String {
            std::thread::sleep(Duration::from_millis(500));
            std::fs::read_to_string(&self.1).unwrap_or_default()
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            run("/bin/launchctl", &["bootout", &format!("{}/{}", domain(), self.0)]);
        }
    }

    fn domain() -> String {
        format!("gui/{}", unsafe { libc::getuid() })
    }

    #[test]
    #[ignore = "needs a Developer ID identity, and starts temporary launchd jobs"]
    fn link_reaches_the_signed_app_and_nothing_else() {
        let all = run("/usr/bin/security", &["find-identity", "-v", "-p", "codesigning"]);
        let company = all.lines().find(|l| l.contains("Developer ID Application")).expect("an identity");
        let company = company.split_whitespace().nth(1).unwrap();
        // The built-in requirement, with only the program's name changed, so nothing here passes for the app.
        let requirement = super::THE_APP.replace("au.com.deverge.millryte", APP);
        assert_ne!(requirement, super::THE_APP);
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().canonicalize().unwrap();

        let job = Job::new(&dir, "app", company, APP);
        assert_eq!(send(&job.0, &requirement, "T1", LINK), Ok(()));
        let heard = job.heard();
        assert!(heard.contains("hello T1 rulebook None"), "the first message holds no link: {heard}");
        assert!(heard.contains("THE-SECRET"), "{heard}");
        assert!(send(&job.0, &requirement, "another", LINK).unwrap_err().contains("did not ask"));
        assert_eq!(job.heard().matches("THE-SECRET").count(), 1);
        // The real requirement refuses this stand-in: only its identifier differs from the app's.
        assert!(send(&job.0, super::THE_APP, "T2", LINK).unwrap_err().contains("is not the Millryte app"));
        assert_eq!(job.heard().matches("THE-SECRET").count(), 1);
        // Closed too early, a link can get lost. The app's own clock shows it with one tool, and needs no crowd.
        let open = heard.split("closed T1 after ").nth(1).and_then(|s| s.split(' ').next()?.parse::<u64>().ok());
        assert!(open >= Some(3000), "it stays open after the reply: {heard}");
        drop(job);

        for (name, identity, identifier) in [("adhoc", "-", APP), ("launcher", company, "proof.rulebook.launcher")] {
            let job = Job::new(&dir, name, identity, identifier);
            assert!(send(&job.0, &requirement, "T1", LINK).unwrap_err().contains("is not the Millryte app"), "{name}");
            let heard = job.heard();
            assert!(heard.contains("hello T1") && !heard.contains("THE-SECRET"), "{name}: {heard}");
        }
        let none = format!("proof.rulebook.{}.none", std::process::id());
        assert!(send(&none, &requirement, "T1", LINK).unwrap_err().contains("is not there"));
    }
}
