//! What every command must know about Millryte, the app that can run this tool: safe mode, the lock an update waits
//! for, and whether this Mac has the records. Without `MILLRYTE_SAFE_MODE`, `MILLRYTE_LOCK_FD` and Millryte's
//! `mac.json` nothing here does anything.
use crate::caller::{self, Mac};
use serde_json::Value;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// This tool's own name, as in `http://rulebook.localhost:4778`.
pub const OWN: &str = "rulebook";
const TOOLS: [&str; 4] = ["drafting-desk", "review-desk", "floor", OWN];

/// A name a copy may have: one label, and never a real tool's. Browsers do not keep cookies apart by port, so
/// a copy at a real tool's name could overwrite the sign-in there.
pub fn is_copy_name(n: &str) -> bool {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    (1..=63).contains(&n.len())
        && n.chars().all(plain)
        && !n.starts_with('-')
        && !n.ends_with('-')
        && !TOOLS.contains(&n)
}

const LOCK_FD: &str = "MILLRYTE_LOCK_FD";

/// A copy on trial: it must not touch the real store or contact anything.
pub fn safe_mode() -> bool {
    std::env::var_os("MILLRYTE_SAFE_MODE").is_some_and(|v| !v.is_empty() && v != "0")
}

fn home() -> Option<PathBuf> {
    // Obeyed in safe mode only, or a stray variable would give the real commands a second lock.
    let moved = std::env::var_os("MILLRYTE_HOME").filter(|v| safe_mode() && !v.is_empty());
    moved.map(PathBuf::from).or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".millryte")))
}

/// Not on this Mac, or not for this caller. A command ends with 78, and trying again will not help.
#[derive(Debug)]
pub struct Stop(pub String);

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Stop {}

/// Looked at before every use of the store, and never kept: a Mac can be joined while a session's MCP server or a
/// page runs here. A joined Mac has no records in use, so what is written on it would be lost to everybody.
/// Gives this Mac, if it has the records for others, and nothing if it was never joined.
pub fn has_the_records() -> Result<Option<Mac>, Stop> {
    // The unit tests must not depend on the Mac they run on. `role` has a test of its own.
    if safe_mode() || cfg!(test) {
        return Ok(None);
    }
    role(&mac_json(std::env::var_os("HOME"), users_home)?).map_err(Stop)
}

/// The same for a program that the app told at its start which Mac this is. If the file names another, neither is
/// believed: a wrong Mac could be noted for good. The app reads the file anew and starts it again.
pub fn has_the_records_as(told: Option<&Mac>) -> Result<Option<Mac>, Stop> {
    let ours = has_the_records()?;
    match (&ours, told) {
        (Some(ours), Some(told)) if ours.id != told.id => Err(Stop(format!(
            "Millryte started this for another Mac ({}) than its mac.json names now ({}). Nothing was done. It starts \
             this again.",
            told.name, ours.name
        ))),
        _ => Ok(ours),
    }
}

/// A program can be started without HOME, and must not take that for a Mac that was never joined.
fn mac_json(home: Option<std::ffi::OsString>, system: impl Fn() -> Option<PathBuf>) -> Result<PathBuf, Stop> {
    let home = home.map(PathBuf::from).filter(|h| h.is_absolute()).or_else(system);
    let home = home.ok_or(Stop("it cannot be told whether this Mac has the records: no home folder".into()))?;
    Ok(home.join(".millryte/mac.json"))
}

fn role(file: &Path) -> Result<Option<Mac>, String> {
    let unclear = |why: String| {
        let file = file.display();
        format!("{file} does not say whether this Mac has the records: {why}. Nothing was done. Open Millryte.")
    };
    // The file itself, and not what it may link to: a link that leads nowhere is not a Mac that was never joined.
    match std::fs::symlink_metadata(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(unclear(e.to_string())),
        Ok(_) => {}
    }
    let all = std::fs::read(file).map_err(|e| unclear(e.to_string()))?;
    let v: Value = serde_json::from_slice(&all).map_err(|_| unclear("it is not JSON".into()))?;
    if v["format"] != 1 {
        return Err(unclear(format!("its format is {}, and this rulebook knows 1", v["format"])));
    }
    match v["role"].as_str() {
        Some("records") => caller::mac(&v).map(Some).map_err(unclear),
        Some("joined") => {
            let tower = caller::mac(&v["records"]).map_err(unclear)?.name;
            Err(format!(
                "this Mac is joined to {tower}, which has the rulebook. Nothing was done here. Use `rulebook` through \
                 Millryte, or start a new session."
            ))
        }
        _ => Err(unclear(format!("its role is {}", v["role"]))),
    }
}

/// As macOS has it, whatever the environment says.
fn users_home() -> Option<PathBuf> {
    let mut buf = vec![0; 16 * 1024];
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found = std::ptr::null_mut();
    let code = unsafe { libc::getpwuid_r(libc::getuid(), &mut entry, buf.as_mut_ptr(), buf.len(), &mut found) };
    if code != 0 || found.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    let dir = unsafe { std::ffi::CStr::from_ptr(entry.pw_dir) };
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes()))).filter(|h| h.is_absolute())
}

/// The number of the lock file this command was handed, if it really is that file.
fn lock_fd() -> Option<i32> {
    let fd: i32 = std::env::var(LOCK_FD).ok()?.parse().ok().filter(|fd| *fd > 2)?;
    is_file(fd, &home()?.join("lock")).then_some(fd)
}

fn is_file(fd: i32, path: &Path) -> bool {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let open = unsafe { libc::fstat(fd, &mut st) } == 0;
    open && std::fs::metadata(path).is_ok_and(|m| (m.dev(), m.ino()) == (st.st_dev as u64, st.st_ino))
}

pub fn close_on_exec(fd: i32, on: bool) -> std::io::Result<()> {
    match unsafe { libc::fcntl(fd, libc::F_SETFD, if on { libc::FD_CLOEXEC } else { 0 }) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// The first thing every command does. Otherwise a program it leaves behind would hold up updates.
pub fn keep_the_lock_here() {
    if let Some(fd) = lock_fd() {
        let _ = close_on_exec(fd, true);
    }
}

/// For the Floor only, which would otherwise wait for an update that is waiting for this command.
pub fn hand_the_lock_to(c: &mut Command) {
    if let Some(fd) = lock_fd() {
        // In the new process, so that nothing else started from here can get it.
        unsafe { c.pre_exec(move || close_on_exec(fd, false)) };
    }
}

/// Whether two paths are one file, or would be once made. A link does not get past it, nor do the two names a
/// Mac has for one folder (`/Users` and `/System/Volumes/Data/Users`), which no comparing of names would find.
/// None: it cannot be told, and that is not a no.
pub fn same_file(a: &Path, b: &Path) -> Option<bool> {
    let ((a, a_rest), (b, b_rest)) = (landing(a)?, landing(b)?);
    Some(id(&a)? == id(&b)? && a_rest == b_rest)
}

/// Whether a path is this folder or leads to something in it, there or not. None: it cannot be told.
pub fn is_in(p: &Path, folder: &Path) -> Option<bool> {
    let ((at, rest), (top, missing)) = (landing(p)?, landing(folder)?);
    let top = id(&top)?;
    if !missing.is_empty() {
        return Some(id(&at)? == top && rest.ends_with(&missing));
    }
    // Without links, so that each step up is the folder it is in.
    for above in at.canonicalize().ok()?.ancestors() {
        if id(above)? == top {
            return Some(true);
        }
    }
    Some(false)
}

fn id(p: &Path) -> Option<(u64, u64)> {
    std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()))
}

/// The deepest part of a path that exists, and the names still to be made in it, the last one first. A Mac's
/// disk usually takes `Rulebook.db` and `rulebook.db` for one name, so those are in lower case. In upper case
/// first, because lower case alone leaves some letters apart that the disk takes for one.
fn landing(p: &Path) -> Option<(PathBuf, Vec<String>)> {
    // Without a slash at the end: with one, a link does not look like a link.
    let plain = |p: PathBuf| p.components().collect::<PathBuf>();
    let mut at = plain(std::path::absolute(p).ok()?);
    let mut rest = Vec::new();
    // A link to a file that does not exist yet has to be followed by hand.
    let mut links = 0;
    loop {
        match std::fs::metadata(&at) {
            Ok(_) => return Some((at, rest)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        match std::fs::read_link(&at) {
            Ok(to) => {
                links += 1;
                if links > 32 {
                    return None;
                }
                at = plain(at.parent()?.join(to));
            }
            Err(_) => {
                // No name here means `..` after a folder that is not there: once it is made, that leads elsewhere.
                rest.push(at.file_name()?.to_str()?.to_uppercase().to_lowercase());
                at.pop();
            }
        }
    }
}

/// Time since the Mac started, asleep or not. `Instant` stands still while it sleeps, so a page left unlocked
/// overnight would still be unlocked in the morning. Setting the Mac's time does not move this clock.
pub fn now() -> std::time::Duration {
    #[cfg(target_os = "macos")]
    const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC_RAW;
    #[cfg(not(target_os = "macos"))]
    const CLOCK: libc::clockid_t = libc::CLOCK_BOOTTIME;
    let mut t: libc::timespec = unsafe { std::mem::zeroed() };
    unsafe { libc::clock_gettime(CLOCK, &mut t) };
    let real = std::time::Duration::new(t.tv_sec as u64, t.tv_nsec as u32);
    #[cfg(test)]
    let real = real + SKIPPED.get();
    real
}

#[cfg(test)]
thread_local!(static SKIPPED: std::cell::Cell<std::time::Duration> = const { std::cell::Cell::new(std::time::Duration::ZERO) });

/// Moves the clock on, for the test that asks.
#[cfg(test)]
pub fn time_passes(d: std::time::Duration) {
    SKIPPED.set(SKIPPED.get() + d);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    #[test]
    fn a_number_counts_only_if_it_is_the_open_lock_file() {
        let d = tempfile::tempdir().unwrap();
        let (lock, other) = (d.path().join("lock"), d.path().join("other"));
        let (l, o) = (std::fs::File::create(&lock).unwrap(), std::fs::File::create(&other).unwrap());
        assert!(is_file(l.as_raw_fd(), &lock));
        assert!(!is_file(o.as_raw_fd(), &lock));
        assert!(!is_file(9999, &lock));
    }

    #[test]
    fn a_mac_has_the_records_or_was_never_joined_or_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("mac.json");
        assert_eq!(role(&file), Ok(None), "never joined");
        assert_eq!(role(&d.path().join("no/folder/mac.json")), Ok(None));
        let id = "c01d".repeat(16);
        let records =
            r#"{"format":1,"role":"records","id":"c01d","name":"Tower","macs":[],"new":1}"#.replace("c01d", &id);
        let joined = r#"{"format":1,"role":"joined","id":"3b6a","name":"Laptop","records":{"id":"c01d","name":"Tower"},"macs":[]}"#;
        let joined = joined.replace("c01d", &id);
        let with = |text: &str| {
            std::fs::write(&file, text).unwrap();
            role(&file)
        };
        assert_eq!(with(&records).unwrap().unwrap(), Mac { id: id.clone(), name: "Tower".into() });
        assert!(with(&joined).unwrap_err().contains("joined to Tower"));
        for text in [
            "",
            "{",
            "null",
            "{}",
            &records.replace("\"format\":1,", ""),
            &records.replace(":1,", ":2,"),
            &records.replace("records", "spare"),
            &records.replace("\"id\"", "\"no\""),
            &joined.replace("records", "record"),
            &joined.replace(&format!(r#"{{"id":"{id}","name":"Tower"}}"#), "null"),
        ] {
            assert!(with(text).unwrap_err().contains("does not say whether"), "{text}");
        }
        for no in caller::tests::no_ids() {
            assert!(with(&records.replace(&id, &no)).unwrap_err().contains("by its id"), "{no:?}");
        }
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink("nowhere", &file).unwrap();
        assert!(role(&file).is_err(), "a link that leads nowhere");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(role(&file).is_err(), "a folder");
        assert!(users_home().is_some_and(|h| h.is_dir()));
        let system = || Some(PathBuf::from("/u"));
        let at = |home: Option<&str>| mac_json(home.map(Into::into), system).unwrap();
        assert_eq!(at(Some("/h")), Path::new("/h/.millryte/mac.json"));
        assert_eq!(
            (at(None), at(Some("h"))),
            (at(Some("/u")), at(Some("/u"))),
            "without a usable HOME, the system is asked"
        );
        assert!(mac_json(None, || None).is_err(), "and if that knows none either, it is not taken for never joined");
    }

    #[test]
    fn two_paths_to_one_file_are_one_file() {
        let d = tempfile::tempdir().unwrap();
        let at = |n: &str| d.path().join(n);
        std::fs::create_dir(at("real")).unwrap();
        std::os::unix::fs::symlink(at("real"), at("folder")).unwrap();
        std::os::unix::fs::symlink("real/new.db", at("dangling")).unwrap();
        std::os::unix::fs::symlink("loop", at("loop")).unwrap();
        for made in [false, true] {
            if made {
                std::fs::write(at("real/new.db"), "").unwrap();
                std::fs::hard_link(at("real/new.db"), at("hard")).unwrap();
                assert_eq!(same_file(&at("hard"), &at("real/new.db")), Some(true));
            }
            for p in ["folder/new.db", "dangling", "real/../real/new.db", "real/NEW.db"] {
                assert_eq!(same_file(&at(p), &at("real/new.db")), Some(true), "{p}, made: {made}");
            }
            assert_eq!(same_file(&at("real/other.db"), &at("real/new.db")), Some(false));
            assert_eq!(same_file(&at("real/\u{17f}ide.db"), &at("real/side.db")), Some(true));
            assert_eq!(same_file(&at("gone/../real/new.db"), &at("real/new.db")), None);
            assert_eq!(same_file(&at("loop"), &at("real/new.db")), None);
            #[cfg(target_os = "macos")]
            {
                // The other name of the same folder.
                let real = d.path().canonicalize().unwrap().join("real/new.db");
                let other = Path::new("/System/Volumes/Data").join(real.strip_prefix("/").unwrap());
                assert!(other.parent().unwrap().exists());
                assert_eq!(same_file(&other, &real), Some(true), "made: {made}");
            }
        }
    }
}
