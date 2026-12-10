use super::http::{Reply, audit, invalid};
use super::*;
use axum::http::StatusCode;
use serde_json::{Value, json};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    days: u16,
    kinds: Vec<u16>,
}

fn current(db: &Connection) -> Result<(Option<Policy>, Option<u32>, i64)> {
    let (policy, last, revision): (String, _, _) = db.query_row(
        "SELECT policy,last_run,revision FROM event_retention WHERE id=1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    Ok((serde_json::from_str(&policy)?, last, revision))
}

pub(super) fn get(db: &Connection) -> Result<Value> {
    let (policy, last, _) = current(db)?;
    Ok(json!({"policy":policy,"last_run":last}))
}

pub(super) fn save(db: &Connection, policy: Option<Policy>) -> Reply<(Value, Value)> {
    if policy.as_ref().is_some_and(|policy| {
        !(1..=3650).contains(&policy.days)
            || !(1..=256).contains(&policy.kinds.len())
            || policy
                .kinds
                .iter()
                .any(|kind| matches!(kind, 5 | 62 | 1984))
    }) {
        return Err(invalid());
    }
    let previous = get(db)?;
    db.execute(
        "UPDATE event_retention SET policy=?,last_run=NULL,revision=revision+1 WHERE id=1",
        [serde_json::to_string(&policy)?],
    )?;
    let next = get(db)?;
    Ok((next.clone(), json!({"previous":previous,"new":next})))
}

impl Admin {
    pub(crate) async fn apply_retention(
        &self,
        store: &crate::store::Store,
        writer: &crate::store::Writer,
    ) -> Result<()> {
        let now = event::now();
        let (policy, last_run, revision) = current(&self.db())?;
        let Some(policy) = policy else {
            return Ok(());
        };
        if last_run.is_some_and(|last| now.saturating_sub(last) < 86_400) {
            return Ok(());
        }
        let until = now.saturating_sub(u32::from(policy.days) * 86_400);
        let json = json!({"kinds":policy.kinds,"until":until}).to_string();
        let filter = crate::pending::parse_filter(&json, Some(until), &store.indexed_tags)?;
        // The native writer persists its job and updates the normal search and event indexes.
        let job = writer
            .delete(crate::pending::Target::Filter {
                filter: Box::new(filter),
                json,
                until: Some(until),
            })
            .await?;
        let mut db = self.db();
        let tx = db.transaction()?;
        tx.execute(
            "UPDATE event_retention SET last_run=? WHERE id=1 AND revision=?",
            params![now, revision],
        )?;
        audit(
            &tx,
            "system",
            "queue-event-retention",
            "events",
            &format!("retention-{now}"),
            StatusCode::ACCEPTED,
            json!({"job_id":job.id,"until":until,"kinds":policy.kinds}),
        )
        .map_err(|_| anyhow::anyhow!("could not audit event retention"))?;
        tx.commit()?;
        Ok(())
    }
}
