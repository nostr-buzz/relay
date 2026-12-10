use super::*;
use crate::{metrics::METRICS, store::Store};
use serde_json::{Value, json};

pub(super) fn process() -> Value {
    let resident_bytes = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status.lines().find_map(|line| {
                line.strip_prefix("VmRSS:")?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
                    .map(|kb| kb.saturating_mul(1024))
            })
        });
    // SAFETY: getrusage populates the output buffer on success.
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    let cpu_seconds = if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } == 0 {
        // SAFETY: getrusage returned success.
        let usage = unsafe { usage.assume_init() };
        Some(
            usage.ru_utime.tv_sec as f64
                + usage.ru_stime.tv_sec as f64
                + (usage.ru_utime.tv_usec as f64 + usage.ru_stime.tv_usec as f64) / 1_000_000.0,
        )
    } else {
        None
    };
    json!({"rss_bytes":resident_bytes,"cpu_seconds":cpu_seconds})
}

pub(super) fn statistics(admin: &Admin, db: &Connection, store: &Store) -> Result<Value> {
    let mut statement = db.prepare("SELECT status,count(*) FROM users GROUP BY status")?;
    let users = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<rusqlite::Result<std::collections::BTreeMap<_, _>>>()?;
    let event_count = store.read().and_then(|txn| txn.len(store.tables.events))?;
    let (queries, query_micros) = METRICS.reqs.totals();
    let (main, bodies) = store.usage()?;
    let accepted = METRICS.events_accepted.get();
    let rejected = METRICS.events_rejected.get();
    let failed = METRICS.events_failed.get();
    let duplicate = METRICS.events_duplicate.get();
    let shadow = METRICS.events_shadow_rejected.get();
    Ok(json!({
        "users":users,"registered_users":users.values().sum::<i64>(),"stored_events":event_count,
        "connections":METRICS.connections.get(),"subscriptions":METRICS.subscriptions.get(),
        "event_database_bytes":main.used.saturating_add(bodies.used),"subscription_query_count":queries,
        "mean_subscription_query_ms":(queries>0).then(||query_micros as f64 / queries as f64 / 1000.0),
        "events_received":accepted.saturating_add(rejected).saturating_add(failed).saturating_add(duplicate).saturating_add(shadow),
        "events_accepted":accepted,"events_rejected":rejected,"duplicate_events":duplicate,
        "event_errors":failed,"query_errors":METRICS.errors_query.get(),
        "uptime_seconds":admin.0.started.elapsed().as_secs(),"process":process(),
    }))
}

pub(super) fn history(db: &Connection, limit: u32, offset: u32) -> Result<Value> {
    let mut query=db.prepare("SELECT sampled_at,statistics FROM statistics_history ORDER BY sampled_at DESC LIMIT ? OFFSET ?")?;
    let rows = query
        .query_map(params![limit, offset], |row| {
            Ok((row.get::<_, u32>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let items=rows.into_iter().map(|(sampled_at,record)|->Result<Value>{
        Ok(json!({"sampled_at":sampled_at,"statistics":serde_json::from_str::<Value>(&record)?}))
    }).collect::<Result<Vec<_>>>()?;
    Ok(json!({"items":items,"limit":limit,"offset":offset}))
}

impl Admin {
    pub(crate) fn collect_statistics(&self, store: &Store) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        let now = event::now();
        let data = statistics(self, &tx, store)?;
        tx.execute(
            "INSERT OR REPLACE INTO statistics_history(sampled_at,statistics) VALUES (?,?)",
            params![now, serde_json::to_string(&data)?],
        )?;
        tx.execute(
            "DELETE FROM statistics_history WHERE sampled_at<?",
            [now.saturating_sub(14 * 86_400)],
        )?;
        tx.commit()?;
        Ok(())
    }
}
