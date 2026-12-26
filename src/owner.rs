//! The user's signature. A passphrase only the user knows becomes a signing key; the store keeps the
//! public half. Each decision is signed together with the signature before it, so a decision that
//! was forged, altered or removed from the middle no longer checks out and is ignored.
use crate::Res;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rusqlite::{Connection, OptionalExtension};
use std::io::Read;

pub const MIN_PASSPHRASE: usize = 10;

pub struct Owner(SigningKey);

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.is_ascii() || !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

pub fn random() -> Res<[u8; 32]> {
    let mut b = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b)
}

fn derive(passphrase: &str, salt: &[u8]) -> Res<SigningKey> {
    let mut seed = [0u8; 32];
    argon2::Argon2::default()
        .hash_password_into(passphrase.as_bytes(), salt, &mut seed)
        .map_err(|e| format!("could not read the passphrase: {e}"))?;
    Ok(SigningKey::from_bytes(&seed))
}

pub fn exists(db: &Connection) -> Res<Option<String>> {
    Ok(db.query_row("SELECT created_at FROM owner", [], |r| r.get(0)).optional()?)
}

/// The same moment as the app reads times: `2026-12-22T09:35:21Z`.
pub fn set_at(db: &Connection) -> Res<Option<String>> {
    let sql = "SELECT strftime('%Y-%m-%dT%H:%M:%SZ', created_at) FROM owner";
    Ok(db.query_row(sql, [], |r| r.get(0)).optional()?.flatten())
}

pub fn public_key(db: &Connection) -> Res<Option<VerifyingKey>> {
    let h: Option<String> = db.query_row("SELECT public_key FROM owner", [], |r| r.get(0)).optional()?;
    let bytes = h.and_then(|h| unhex(&h)).and_then(|b| <[u8; 32]>::try_from(b).ok());
    Ok(bytes.and_then(|b| VerifyingKey::from_bytes(&b).ok()))
}

/// Set once. There is no way to change it here, because that would let anyone become the user. The page
/// calls this only for someone who came by the one-time link.
pub fn choose(db: &Connection, passphrase: &str) -> Res<Owner> {
    if passphrase.chars().count() < MIN_PASSPHRASE {
        return Err(format!("use at least {MIN_PASSPHRASE} characters").into());
    }
    let salt = random()?;
    let key = derive(passphrase, &salt)?;
    let n = db.execute(
        "INSERT OR IGNORE INTO owner (id,salt,public_key) VALUES (1,?1,?2)",
        [hex(&salt), hex(key.verifying_key().as_bytes())],
    )?;
    if n == 0 {
        return Err("a passphrase has already been chosen".into());
    }
    Ok(Owner(key))
}

pub fn unlock(db: &Connection, passphrase: &str) -> Res<Owner> {
    let salt: Option<String> = db.query_row("SELECT salt FROM owner", [], |r| r.get(0)).optional()?;
    let salt = salt.and_then(|s| unhex(&s)).ok_or("choose a passphrase first")?;
    let key = derive(passphrase, &salt)?;
    if public_key(db)? != Some(key.verifying_key()) {
        return Err("that is not the passphrase".into());
    }
    Ok(Owner(key))
}

pub fn payload(id: i64, rule: i64, at: &str, kind: &str, data: &str, before: &str) -> String {
    serde_json::json!(["rulebook-1", id, rule, at, kind, data, before]).to_string()
}

pub fn signed(key: &VerifyingKey, payload: &str, sig: &str) -> bool {
    unhex(sig).and_then(|b| Signature::from_slice(&b).ok()).is_some_and(|s| key.verify(payload.as_bytes(), &s).is_ok())
}

/// The newest signature that checks out, following the chain from the start.
pub fn last_signature(db: &Connection) -> Res<String> {
    let Some(key) = public_key(db)? else { return Ok(String::new()) };
    let mut last = String::new();
    let mut q = db.prepare("SELECT id,rule_id,at,kind,data,sig FROM events WHERE sig IS NOT NULL ORDER BY id")?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let (at, kind, data, sig): (String, String, String, String) = (r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?);
        if signed(&key, &payload(r.get(0)?, r.get(1)?, &at, &kind, &data, &last), &sig) {
            last = sig;
        }
    }
    Ok(last)
}

impl Owner {
    pub fn is_stored(&self, db: &Connection) -> Res<bool> {
        Ok(public_key(db)? == Some(self.0.verifying_key()))
    }

    pub fn sign(&self, payload: &str) -> String {
        hex(&self.0.sign(payload.as_bytes()).to_bytes())
    }
}
