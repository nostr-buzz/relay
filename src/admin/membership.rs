use super::http::{
    App, Rejection, Reply, audit, forbidden, input, invalid, read_body, registration_open, response,
};
use super::*;
use axum::{
    Router,
    extract::{Request, State},
    http::StatusCode as Status,
    response::{Html, Response},
    routing::{get, post},
};
use serde_json::{Value, json};

const PURPOSE: &str = "nostr-buzz-relay-membership";
const TTL: u32 = 300;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/membership", get(page))
        .route(
            "/membership/form.js",
            get(|| async {
                (
                    [(
                        axum::http::header::CONTENT_TYPE,
                        "text/javascript; charset=utf-8",
                    )],
                    include_str!("membership.js"),
                )
            }),
        )
        .route("/api/v1/membership/challenge", post(challenge))
        .route("/api/v1/membership", post(register))
}

async fn page(State(app): State<App>) -> Html<String> {
    let code = if registration_open(&app.admin.db()).unwrap_or(false) {
        r#"<details class="membership-invite"><summary>I have an invitation code</summary>
        <label>Invitation code <input name="invite" autocomplete="off" maxlength="64" pattern="[0-9a-fA-F]{64}" dir="ltr"></label></details>"#
    } else {
        r#"<label>Invitation code <input name="invite" autocomplete="off" maxlength="64" pattern="[0-9a-fA-F]{64}" dir="ltr" required></label>"#
    };
    Html(include_str!("membership.html").replace("<!-- invitation-code -->", code))
}

async fn challenge(State(app): State<App>) -> Response {
    let result = (|| -> Reply<_> {
        let db = app.admin.db();
        let now = event::now();
        db.execute(
            "DELETE FROM membership_challenges WHERE expires_at<=?",
            [now],
        )?;
        let challenge = random_hex::<32>()?;
        let added = db.execute(
            "INSERT INTO membership_challenges(challenge,expires_at)
            SELECT ?,? WHERE (SELECT COUNT(*) FROM membership_challenges)<2000",
            params![challenge, now + TTL],
        )?;
        if added == 0 {
            return Err(Rejection(
                Status::TOO_MANY_REQUESTS,
                "Try again in one minute",
            ));
        }
        Ok((
            Status::CREATED,
            json!({"challenge":challenge,"relay":app.relay_url,"kind":crate::auth::AUTH,"purpose":PURPOSE,"expires_at":now+TTL}),
        ))
    })();
    response(
        result,
        &random_hex::<16>().unwrap_or_else(|_| "unavailable".into()),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    event: event::Event,
    #[serde(default)]
    display_name: String,
    invite: Option<String>,
}

async fn register(State(app): State<App>, request: Request) -> Response {
    let id = random_hex::<16>().unwrap_or_else(|_| "unavailable".into());
    let result = async {
        let input: Registration = input(&read_body(request.into_body()).await?)?;
        let request_id = id.clone();
        tokio::task::spawn_blocking(move || -> Reply<_> {
            if input.display_name.len()>160 || input.event.tag("purpose")!=Some(PURPOSE) {
                return Err(invalid());
            }
            let challenge = input.event.tag("challenge").filter(|value| event::decode_hex::<32>(value).is_some()).ok_or_else(invalid)?;
            let now = event::now();
            let key = crate::auth::verify(&input.event, challenge, &[&app.relay_url], now).map(hex::encode).map_err(|_| forbidden())?;
            let mut db = app.admin.db();
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if tx.execute("DELETE FROM membership_challenges WHERE challenge=? AND expires_at>?", params![challenge,now])? == 0 {
                return Err(forbidden());
            }
            if let Some(invite) = &input.invite {
                if event::decode_hex::<32>(invite).is_none() ||
                    tx.execute("UPDATE invitations SET used_at=?1 WHERE digest=?2 AND used_at IS NULL AND revoked_at IS NULL AND expires_at>?1 AND (pubkey IS NULL OR pubkey=?3)",
                        params![now,hash(invite).as_slice(),key])? == 0 { return Err(forbidden()); }
            } else {
                let open: bool = tx.query_row("SELECT registration_open FROM settings WHERE id=1", [], |r| r.get(0))?;
                if !open { return Err(forbidden()); }
            }
            if tx.execute("INSERT OR IGNORE INTO users(pubkey,display_name,status,created_at) VALUES (?,?,'pending',?)", params![key,input.display_name,now])? == 0 {
                return Err(Rejection(Status::CONFLICT, "A membership already exists for this key"));
            }
            audit(&tx,&key,"request-membership","membership",&request_id,Status::CREATED,Value::Null)?;
            tx.commit()?;
            Ok((Status::CREATED,json!({"status":"pending"})))
        }).await.map_err(anyhow::Error::from)?
    }.await;
    response(result, &id)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Invitation {
    pubkey: Option<String>,
    ttl_seconds: u32,
}

pub(super) fn issue(db: &Connection, input: Invitation) -> Reply<(Value, Value)> {
    if !(60..=2_592_000).contains(&input.ttl_seconds) {
        return Err(invalid());
    }
    let key = input
        .pubkey
        .as_deref()
        .map(pubkey)
        .transpose()
        .map_err(|_| invalid())?;
    let id = random_hex::<16>()?;
    let code = random_hex::<32>()?;
    let expires_at = event::now().saturating_add(input.ttl_seconds);
    db.execute(
        "INSERT INTO invitations(id,digest,pubkey,expires_at) VALUES (?,?,?,?)",
        params![id, hash(&code).as_slice(), key, expires_at],
    )?;
    Ok((
        json!({"id":id,"code":code,"expires_at":expires_at}),
        json!({"id":id,"pubkey":key,"expires_at":expires_at}),
    ))
}

pub(super) fn revoke(db: &Connection, id: &str) -> Reply<Value> {
    let changed = db.execute(
        "UPDATE invitations SET revoked_at=COALESCE(revoked_at,?) WHERE id=?",
        params![event::now(), id],
    )?;
    if changed == 0 {
        return Err(super::http::missing());
    }
    Ok(json!({"id":id,"revoked":true}))
}

pub(super) fn list(db: &Connection, limit: u32, offset: u32) -> Reply<Value> {
    let mut query = db.prepare("SELECT id,pubkey,expires_at,used_at,revoked_at FROM invitations ORDER BY rowid DESC LIMIT ? OFFSET ?")?;
    let items = query.query_map(params![limit,offset], |row| Ok(json!({
        "id":row.get::<_,String>(0)?, "pubkey":row.get::<_,Option<String>>(1)?, "expires_at":row.get::<_,u32>(2)?,
        "used_at":row.get::<_,Option<u32>>(3)?, "revoked_at":row.get::<_,Option<u32>>(4)?
    })))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"items":items,"limit":limit,"offset":offset}))
}
