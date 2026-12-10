use std::collections::HashMap;
use std::net::IpAddr;

use super::http::{Reply, invalid, missing};
use super::*;
use serde_json::{Value, json};

const GLOBAL: &str = "*";
const WINDOWS: [u32; 3] = [60, 3600, 86_400];

#[derive(Clone, Copy, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct Limits {
    events_per_minute: Option<u32>,
    events_per_hour: Option<u32>,
    events_per_day: Option<u32>,
    max_event_bytes: Option<u32>,
    #[serde(default)]
    connections_per_ip: Option<u32>,
    #[serde(default)]
    requests_per_minute: Option<u32>,
}

impl Limits {
    fn values(self) -> [Option<u32>; 3] {
        [
            self.events_per_minute,
            self.events_per_hour,
            self.events_per_day,
        ]
    }

    fn with_defaults(self, other: Self) -> Self {
        Self {
            events_per_minute: self.events_per_minute.or(other.events_per_minute),
            events_per_hour: self.events_per_hour.or(other.events_per_hour),
            events_per_day: self.events_per_day.or(other.events_per_day),
            max_event_bytes: self.max_event_bytes.or(other.max_event_bytes),
            connections_per_ip: other.connections_per_ip,
            requests_per_minute: self.requests_per_minute.or(other.requests_per_minute),
        }
    }
}

pub(super) fn get(db: &Connection, author: Option<&str>) -> Reply<(String, Limits)> {
    let key = if let Some(author) = author {
        let key = pubkey(author).map_err(|_| invalid())?;
        Admin::member(db, &key)?.ok_or_else(missing)?;
        key
    } else {
        GLOBAL.into()
    };
    Ok((key.clone(), read(db, &key)?))
}

pub(super) fn save(
    db: &Connection,
    author: Option<&str>,
    current: Limits,
) -> Reply<(Value, Value)> {
    if author.is_some() && current.connections_per_ip.is_some() {
        return Err(invalid());
    }
    let (key, previous) = get(db, author)?;
    db.execute("INSERT INTO publish_limits (subject,limits) VALUES (?,?) ON CONFLICT(subject) DO UPDATE SET limits=excluded.limits",
        params![key,serde_json::to_string(&current)?])?;
    Ok((json!(current), json!({"previous":previous,"new":current})))
}

fn read(db: &Connection, subject: &str) -> Result<Limits> {
    let stored: Option<String> = db
        .query_row(
            "SELECT limits FROM publish_limits WHERE subject=?",
            [subject],
            |r| r.get(0),
        )
        .optional()?;
    Ok(stored
        .map(|value| serde_json::from_str(&value))
        .transpose()?
        .unwrap_or_default())
}

impl Admin {
    pub(crate) fn open_connection(&self, ip: IpAddr) -> Result<Option<ConnectionSlot>> {
        let limit = read(&self.db(), GLOBAL)?.connections_per_ip;
        let mut traffic = self.traffic();
        let connections = traffic.connections.entry(ip).or_default();
        if limit.is_some_and(|limit| *connections >= limit) {
            if *connections == 0 {
                traffic.connections.remove(&ip);
            }
            return Ok(None);
        }
        *connections += 1;
        Ok(Some(ConnectionSlot {
            admin: self.clone(),
            ip,
        }))
    }

    pub(crate) fn admit_request(
        &self,
        ip: Option<IpAddr>,
        keys: &crate::auth::Authed,
    ) -> Result<bool> {
        let mut limits = Vec::new();
        {
            let db = self.db();
            let global = read(&db, GLOBAL)?;
            if let (Some(ip), Some(limit)) = (ip, global.requests_per_minute) {
                limits.push((Subject::Ip(ip), limit));
            }
            for key in keys {
                let policy = read(&db, &hex::encode(key))?.with_defaults(global);
                if let Some(limit) = policy.requests_per_minute {
                    limits.push((Subject::Key(*key), limit));
                }
            }
        }
        if limits.is_empty() {
            return Ok(true);
        }
        let window = event::now() / 60;
        let mut traffic = self.traffic();
        if window != traffic.window {
            traffic.window = window;
            traffic.requests.clear();
        }
        if limits
            .iter()
            .any(|(subject, limit)| traffic.requests.get(subject).copied().unwrap_or(0) >= *limit)
        {
            return Ok(false);
        }
        let new_subjects = limits
            .iter()
            .filter(|(subject, _)| !traffic.requests.contains_key(subject))
            .count();
        if traffic.requests.len() + new_subjects > 50_000 {
            return Ok(false);
        }
        for (subject, _) in limits {
            *traffic.requests.entry(subject).or_default() += 1;
        }
        Ok(true)
    }

    fn traffic(&self) -> MutexGuard<'_, Traffic> {
        self.0
            .socket_traffic
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    pub(crate) fn admit_event(&self, author: &str, bytes: usize) -> Result<bool> {
        let policy = {
            let db = self.db();
            let default = read(&db, GLOBAL)?;
            read(&db, author)?.with_defaults(default)
        };
        let limits = policy.values();
        if policy
            .max_event_bytes
            .is_some_and(|max| bytes > max as usize)
        {
            return Ok(false);
        }
        if limits.iter().all(Option::is_none) {
            return Ok(true);
        }
        let day = event::now() / WINDOWS[2];
        let now = event::now();
        let mut use_counts = self
            .0
            .publish_usage
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if use_counts.day != day {
            use_counts.day = day;
            use_counts.keys.clear();
        }
        if use_counts.keys.len() >= 50_000 && !use_counts.keys.contains_key(author) {
            return Ok(false);
        }
        let counter = use_counts.keys.entry(author.into()).or_default();
        for (index, slot) in counter.iter_mut().enumerate() {
            let epoch = now / WINDOWS[index];
            if epoch != slot.0 {
                *slot = (epoch, 0);
            }
            if limits[index].is_some_and(|limit| slot.1 >= limit) {
                return Ok(false);
            }
        }
        for slot in counter {
            slot.1 = slot.1.saturating_add(1);
        }
        Ok(true)
    }
}

#[derive(Default)]
pub(super) struct Volume {
    day: u32,
    keys: HashMap<String, [(u32, u32); 3]>,
}

#[derive(Hash, PartialEq, Eq)]
enum Subject {
    Ip(IpAddr),
    Key([u8; 32]),
}

#[derive(Default)]
pub(super) struct Traffic {
    connections: HashMap<IpAddr, u32>,
    window: u32,
    requests: HashMap<Subject, u32>,
}

pub(crate) struct ConnectionSlot {
    admin: Admin,
    ip: IpAddr,
}

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        let mut traffic = self.admin.traffic();
        if let Some(count) = traffic.connections.get_mut(&self.ip) {
            *count -= 1;
            if *count == 0 {
                traffic.connections.remove(&self.ip);
            }
        }
    }
}
