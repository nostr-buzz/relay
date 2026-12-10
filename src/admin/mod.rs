//! Local administration database. The relay's event database and signing key are independent.
mod events;
mod http;
mod limits;
mod membership;
mod observability;
mod profile;
mod retention;
mod roles;
mod totp;

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::event;

pub(crate) use http::routes;
pub(crate) use limits::ConnectionSlot;

const MIGRATION: &str = include_str!("schema.sql");

#[derive(Clone)]
pub struct Admin(Arc<Inner>);

struct Inner {
    db: Mutex<Connection>,
    bootstrap: [u8; 32],
    totp: Option<totp::Totp>,
    publish_usage: Mutex<limits::Volume>,
    socket_traffic: Mutex<limits::Traffic>,
    started: Instant,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Public,
    Private,
    Hybrid,
}

impl Mode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Private => "private",
            Self::Hybrid => "hybrid",
        }
    }

    fn parse(s: &str) -> Result<Self> {
        match s {
            "public" => Ok(Self::Public),
            "private" => Ok(Self::Private),
            "hybrid" => Ok(Self::Hybrid),
            _ => anyhow::bail!("invalid stored relay mode"),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Read {
    Count,
    Subscription,
    SearchCount,
    SearchSubscription,
    Sync,
}

impl Read {
    pub(crate) fn query(search: bool, subscription: bool) -> Self {
        match (search, subscription) {
            (false, false) => Self::Count,
            (false, true) => Self::Subscription,
            (true, false) => Self::SearchCount,
            (true, true) => Self::SearchSubscription,
        }
    }
}

impl Admin {
    pub fn load(data_dir: &Path, hash_file: &Path, totp_file: Option<&Path>) -> Result<Self> {
        let digest =
            std::fs::read_to_string(hash_file).context("read administrator bootstrap digest")?;
        let hash = event::decode_hex(digest.trim())
            .context("administrator bootstrap digest must be 64 hex characters")?;
        let totp = totp_file.map(totp::Totp::load).transpose()?;
        Self::open_with_totp(&data_dir.join("administration.sqlite"), hash, totp)
    }

    pub fn open(path: &Path, bootstrap: [u8; 32]) -> Result<Self> {
        Self::open_with_totp(path, bootstrap, None)
    }

    fn open_with_totp(path: &Path, bootstrap: [u8; 32], totp: Option<totp::Totp>) -> Result<Self> {
        let mut db = Connection::open(path).context("open relay administration database")?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.pragma_update(None, "foreign_keys", true)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: u32 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let migrations = [
            MIGRATION,
            include_str!("roles.sql"),
            include_str!("rate_limits.sql"),
            include_str!("profile.sql"),
            include_str!("observability.sql"),
            include_str!("totp.sql"),
            include_str!("moderation.sql"),
        ];
        ensure!(
            version as usize <= migrations.len(),
            "unsupported administration database schema {version}"
        );
        for migration in &migrations[version as usize..] {
            tx.execute_batch(migration)?;
        }
        tx.commit()?;
        Ok(Self(Arc::new(Inner {
            db: Mutex::new(db),
            bootstrap,
            totp,
            publish_usage: Mutex::default(),
            socket_traffic: Mutex::default(),
            started: Instant::now(),
        })))
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        self.0.db.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn mode(db: &Connection) -> Result<Mode> {
        Mode::parse(
            &db.query_row("SELECT mode FROM settings WHERE id=1", [], |r| {
                r.get::<_, String>(0)
            })?,
        )
    }

    pub(crate) fn public_profile(&self) -> Result<(Mode, profile::PublicProfile)> {
        let db = self.db();
        Ok((Self::mode(&db)?, profile::PublicProfile::from_db(&db)?))
    }

    fn member(db: &Connection, pubkey: &str) -> rusqlite::Result<Option<Member>> {
        db.query_row(
            "SELECT pubkey,display_name,notes,status,created_at,approved_at,expires_at,
                 can_read,can_publish,can_subscribe,can_search,can_sync,allowed_kinds,role
                 FROM users WHERE pubkey=?",
            [pubkey],
            Member::row,
        )
        .optional()
    }

    fn role_permissions(db: &Connection, member: &Member) -> Result<Permissions> {
        let encoded: String = db.query_row(
            "SELECT permissions FROM roles WHERE name=?",
            [&member.role],
            |r| r.get(0),
        )?;
        Ok(serde_json::from_str(&encoded)?)
    }

    pub(crate) fn publisher(
        &self,
        author: &str,
        kind: u16,
        authed: &crate::auth::Authed,
        protected_gift_wrap: bool,
    ) -> Result<std::result::Result<[u8; 32], &'static str>> {
        const DENIED: &str = "restricted: event author is not authorized to publish this kind";
        let pubkey: [u8; 32] = event::decode_hex(author).context("invalid publishing key")?;
        let db = self.db();
        let mode = Self::mode(&db)?;
        if let Some(member) = Self::member(&db, author)? {
            if mode == Mode::Private && !authed.contains(&pubkey) {
                return Ok(Err(if authed.is_empty() {
                    "auth-required: authenticate as the event author"
                } else {
                    DENIED
                }));
            }
            return Ok(if Self::may_publish(&db, &member, kind)? {
                Ok(pubkey)
            } else {
                Err(DENIED)
            });
        }
        if mode == Mode::Public {
            return Ok(Ok(pubkey));
        }
        if protected_gift_wrap {
            // NIP-59 signs the outer envelope with a fresh key. Accept it
            // from a single NIP-42 identity and charge that member's limits.
            if authed.is_empty() {
                return Ok(Err("auth-required: authenticate as the gift wrap sender"));
            }
            if authed.len() == 1 {
                let sender = authed.iter().next().expect("one authenticated identity");
                if let Some(member) = Self::member(&db, &hex::encode(sender))?
                    && Self::may_publish(&db, &member, kind)?
                {
                    return Ok(Ok(*sender));
                }
            }
        } else if mode == Mode::Private && authed.is_empty() {
            return Ok(Err("auth-required: authenticate as the event author"));
        }
        Ok(Err(DENIED))
    }

    fn may_publish(db: &Connection, member: &Member, kind: u16) -> Result<bool> {
        Ok(!member.denied()
            && member.status == "active"
            && member.permissions.can_publish(kind)
            && Self::role_permissions(db, member)?.can_publish(kind))
    }

    pub(crate) fn may_read(&self, keys: &crate::auth::Authed, operation: Read) -> Result<bool> {
        let db = self.db();
        let mode = Self::mode(&db)?;
        if keys.is_empty() {
            return Ok(mode != Mode::Private);
        }
        for key in keys {
            match Self::member(&db, &hex::encode(key))? {
                Some(member)
                    if !member.denied()
                        && member.status == "active"
                        && member.permissions.reads(operation)
                        && Self::role_permissions(&db, &member)?.reads(operation) =>
                {
                    continue;
                }
                None if mode != Mode::Private => continue,
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    #[cfg(test)]
    pub(crate) fn test_member(&self, pubkey: &str, status: &str) {
        self.db()
            .execute(
                "INSERT INTO users (pubkey,status,created_at) VALUES (?,?,?)
            ON CONFLICT(pubkey) DO UPDATE SET status=excluded.status",
                params![pubkey, status, event::now()],
            )
            .unwrap();
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Permissions {
    read: bool,
    publish: bool,
    subscribe: bool,
    search: bool,
    sync: bool,
    kinds: Option<Vec<u16>>,
}

impl Default for Permissions {
    fn default() -> Self {
        Self {
            read: true,
            publish: true,
            subscribe: true,
            search: true,
            sync: false,
            kinds: None,
        }
    }
}

impl Permissions {
    fn can_publish(&self, kind: u16) -> bool {
        self.publish
            && self
                .kinds
                .as_ref()
                .is_none_or(|kinds| kinds.contains(&kind))
    }

    fn reads(&self, operation: Read) -> bool {
        self.read
            && match operation {
                Read::Count => true,
                Read::Subscription => self.subscribe,
                Read::SearchCount => self.search,
                Read::SearchSubscription => self.search && self.subscribe,
                Read::Sync => self.sync,
            }
    }
}

#[derive(Serialize)]
struct Member {
    pubkey: String,
    display_name: String,
    notes: String,
    status: String,
    created_at: u32,
    approved_at: Option<u32>,
    role: String,
    expires_at: Option<u32>,
    permissions: Permissions,
}

impl Member {
    fn row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let kinds = row
            .get::<_, Option<String>>(12)?
            .map(|s| {
                serde_json::from_str::<Vec<u16>>(&s).map_err(|err| {
                    rusqlite::Error::FromSqlConversionFailure(
                        12,
                        rusqlite::types::Type::Text,
                        Box::new(err),
                    )
                })
            })
            .transpose()?;
        Ok(Self {
            pubkey: row.get(0)?,
            display_name: row.get(1)?,
            notes: row.get(2)?,
            status: row.get(3)?,
            created_at: row.get(4)?,
            approved_at: row.get(5)?,
            expires_at: row.get(6)?,
            role: row.get(13)?,
            permissions: Permissions {
                read: row.get(7)?,
                publish: row.get(8)?,
                subscribe: row.get(9)?,
                search: row.get(10)?,
                sync: row.get(11)?,
                kinds,
            },
        })
    }

    fn denied(&self) -> bool {
        matches!(self.status.as_str(), "blocked" | "suspended")
            || self.expires_at.is_some_and(|time| time <= event::now())
    }
}

fn hash(secret: &str) -> [u8; 32] {
    Sha256::digest(secret.as_bytes()).into()
}

fn secret_matches(secret: &str, digest: &[u8; 32]) -> bool {
    bool::from(hash(secret).ct_eq(digest))
}

fn random_hex<const N: usize>() -> Result<String> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes)
        .map_err(|error| anyhow::anyhow!("secure random generator: {error}"))?;
    Ok(hex::encode(bytes))
}

fn pubkey(input: &str) -> Result<String> {
    let candidate = input.trim();
    let bytes = match event::decode_hex::<32>(&candidate.to_ascii_lowercase()) {
        Some(bytes) => bytes,
        None => {
            ensure!(candidate.len() == 63, "invalid Nostr public key");
            let checked =
                bech32::primitives::decode::CheckedHrpstring::new::<bech32::Bech32>(candidate)?;
            ensure!(
                checked.hrp().as_str() == "npub",
                "invalid public key prefix"
            );
            checked
                .byte_iter()
                .collect::<Vec<_>>()
                .try_into()
                .map_err(|_| anyhow::anyhow!("invalid public key length"))?
        }
    };
    secp256k1::XOnlyPublicKey::from_byte_array(bytes)?;
    Ok(hex::encode(bytes))
}
