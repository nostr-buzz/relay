use super::http::{App, Reply, audit, forbidden, input, invalid, missing, read_body};
use super::*;
use crate::store::Store;
use axum::{
    extract::Request,
    http::{Method, StatusCode as Status},
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

pub(super) fn inspect(store: &Store, id: &str) -> Reply<Value> {
    let id = event::decode_hex::<32>(id).ok_or_else(invalid)?;
    let txn = store.read().map_err(anyhow::Error::from)?;
    let seq = store
        .seq_of(&txn, &id)
        .map_err(anyhow::Error::from)?
        .ok_or_else(missing)?;
    let event = store
        .load(&txn, seq)
        .map_err(anyhow::Error::from)?
        .ok_or_else(missing)?;
    Ok(serde_json::from_str(&event.to_json())?)
}

type Fields<'a> = std::collections::HashMap<std::borrow::Cow<'a, str>, std::borrow::Cow<'a, str>>;

pub(super) fn list(app: &App, fields: &Fields<'_>, limit: u32) -> Reply<Value> {
    let mut document = serde_json::Map::new();
    document.insert("limit".into(), json!(limit));
    if let Some(author) = fields.get("author") {
        document.insert(
            "authors".into(),
            json!([pubkey(author).map_err(|_| invalid())?]),
        );
    }
    if let Some(kind) = fields.get("kind") {
        document.insert(
            "kinds".into(),
            json!([kind.parse::<u16>().map_err(|_| invalid())?]),
        );
    }
    for field in ["since", "until"] {
        if let Some(value) = fields.get(field) {
            document.insert(
                field.into(),
                json!(value.parse::<u32>().map_err(|_| invalid())?),
            );
        }
    }
    let filter =
        crate::filter::Filter::parse(&Value::Object(document), &app.store.indexed_tags, 10)
            .map_err(|_| invalid())?;
    let matches = crate::query::run(
        &app.store,
        None,
        None,
        &[filter],
        limit.into(),
        limit.into(),
        |_| true,
        &CancellationToken::new(),
    )?;
    let items = matches
        .events
        .iter()
        .map(|event| serde_json::from_str::<Value>(event))
        .collect::<serde_json::Result<Vec<_>>>()?;
    Ok(json!({"items":items,"limit":limit}))
}

fn review(db: &Connection, id: &str) -> Result<Value> {
    Ok(db.query_row(
        "SELECT status,reason,reviewed_at FROM report_reviews WHERE id=?",
        [id],
        |row| Ok(json!({"status":row.get::<_,String>(0)?,"reason":row.get::<_,String>(1)?,"reviewed_at":row.get::<_,u32>(2)?})),
    ).optional()?.unwrap_or_else(|| json!({"status":"open"})))
}

pub(super) fn reports(
    app: &App,
    db: &Connection,
    mut fields: Fields<'_>,
    limit: u32,
) -> Reply<Value> {
    fields.insert("kind".into(), "1984".into());
    let mut result = list(app, &fields, limit)?;
    if let Some(items) = result["items"].as_array_mut() {
        for report in items {
            let id = report["id"].as_str().ok_or_else(invalid)?;
            report["review"] = review(db, id)?;
        }
    }
    Ok(result)
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Decision {
    Dismissed,
    Actioned,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Review {
    status: Decision,
    reason: String,
}

pub(super) fn review_report(
    db: &Connection,
    store: &Store,
    id: &str,
    change: Review,
) -> Reply<(Value, Value)> {
    let report = inspect(store, id)?;
    if report["kind"] != 1984 {
        return Err(missing());
    }
    let id = report["id"].as_str().ok_or_else(invalid)?;
    let reason = change.reason.trim();
    if reason.is_empty() || reason.len() > 500 {
        return Err(invalid());
    }
    let status = match change.status {
        Decision::Dismissed => "dismissed",
        Decision::Actioned => "actioned",
    };
    let previous = review(db, id)?;
    db.execute(
        "INSERT INTO report_reviews (id,status,reason,reviewed_at) VALUES (?,?,?,?) ON CONFLICT(id) DO UPDATE
         SET status=excluded.status,reason=excluded.reason,reviewed_at=excluded.reviewed_at",
        params![id, status, reason, event::now()],
    )?;
    let next = review(db, id)?;
    Ok((next.clone(), json!({"previous":previous,"new":next})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Moderation {
    reason: String,
    #[serde(default)]
    ids: Vec<String>,
}

pub(super) async fn delete(
    app: App,
    request: Request,
    target: String,
    request_id: String,
) -> Reply<(Status, Value)> {
    let (parts, body) = request.into_parts();
    let (secret, browser) = super::http::credential(&parts.headers)?;
    if browser && !super::http::same_origin(&parts.headers, &app.origin) {
        return Err(forbidden());
    }
    let secret = secret.to_owned();
    let body: Moderation = input(&read_body(body).await?)?;
    if body.reason.trim().is_empty() || body.reason.len() > 500 {
        return Err(invalid());
    }
    let ids = if parts.method == Method::DELETE {
        if !body.ids.is_empty() {
            return Err(invalid());
        }
        vec![
            target
                .strip_prefix("events/")
                .ok_or_else(invalid)?
                .to_owned(),
        ]
    } else {
        if !(1..=100).contains(&body.ids.len()) {
            return Err(invalid());
        }
        body.ids
    };
    let ids = ids
        .iter()
        .map(|id| event::decode_hex::<32>(id).ok_or_else(invalid))
        .collect::<Reply<Vec<_>>>()?;
    let permit_app = app.clone();
    let permit_request = request_id.clone();
    let (actor, seqs) = tokio::task::spawn_blocking(move || -> Reply<_> {
        let db = permit_app.admin.db();
        let actor = super::http::authenticate(&db, &secret, browser)?;
        if !actor.scopes.iter().any(|scope| scope == "events:delete") {
            return Err(forbidden());
        }
        let txn = permit_app.store.read().map_err(anyhow::Error::from)?;
        let mut seqs = roaring::RoaringTreemap::new();
        for id in ids {
            if let Some(seq) = permit_app
                .store
                .seq_of(&txn, &id)
                .map_err(anyhow::Error::from)?
            {
                if permit_app
                    .store
                    .load(&txn, seq)
                    .map_err(anyhow::Error::from)?
                    .is_some()
                {
                    seqs.insert(seq);
                }
            }
        }
        let status = if seqs.is_empty() {
            Status::NOT_FOUND
        } else {
            Status::ACCEPTED
        };
        audit(
            &db,
            &actor.id,
            "request-event-removal",
            &target,
            &permit_request,
            status,
            json!({"reason":body.reason,"event_count":seqs.len()}),
        )?;
        if seqs.is_empty() {
            return Err(missing());
        }
        Ok((actor, seqs))
    })
    .await
    .map_err(anyhow::Error::from)??;
    let count = seqs.len();
    let result = app
        .writer
        .delete(crate::pending::Target::Seqs(Arc::new(seqs)))
        .await;
    let status = if result.is_ok() {
        Status::ACCEPTED
    } else {
        Status::INTERNAL_SERVER_ERROR
    };
    audit(
        &app.admin.db(),
        &actor.id,
        "queue-event-removal",
        "events",
        &request_id,
        status,
        result
            .as_ref()
            .ok()
            .map_or(Value::Null, |job| json!({"job_id":job.id})),
    )?;
    let job = result?;
    Ok((Status::ACCEPTED, json!({"job_id":job.id,"events":count})))
}
