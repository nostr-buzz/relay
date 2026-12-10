use axum::body::{Body, to_bytes};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode as Status, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::store::Store;

use super::*;

const COOKIE: &str = "__Host-nostr_buzz_relay_admin";
const SESSION_SECONDS: u32 = 28_800;
const MAX_BODY: usize = 16_384;
const ALL_SCOPES: &[&str] = &[
    "users:read",
    "users:write",
    "tokens:manage",
    "settings:read",
    "settings:write",
    "statistics:read",
    "audit:read",
    "events:read",
    "events:delete",
];

#[derive(Clone)]
pub(super) struct App {
    pub(super) admin: Admin,
    pub(super) store: Arc<Store>,
    pub(super) writer: crate::store::Writer,
    pub(super) origin: String,
    pub(super) relay_url: String,
}

pub(crate) fn routes(
    admin: Admin,
    store: Arc<Store>,
    public_url: String,
    relay_url: String,
    writer: crate::store::Writer,
) -> Router {
    let origin = url::Url::parse(&public_url)
        .map(|url| url.origin().ascii_serialization())
        .unwrap_or_default();
    let app = App {
        admin,
        store,
        writer,
        origin,
        relay_url,
    };
    Router::new()
        .merge(super::membership::routes())
        .route("/admin/docs", get(swagger))
        .route("/admin/docs.js", get(|| async {
            ([(header::CONTENT_TYPE,"text/javascript; charset=utf-8")],
              "SwaggerUIBundle({url:'/api/v1/admin/openapi.json',dom_id:'#swagger-ui',validatorUrl:null,persistAuthorization:false});")
        }))
        .route("/admin", get(panel))
        .route("/admin/login.css", get(|| async {
            ([(header::CONTENT_TYPE,"text/css; charset=utf-8")], include_str!("login.css"))
        }))
        .route(
            "/admin/panel.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("panel.css"),
                )
            }),
        )
        .route(
            "/admin/panel.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("panel.js"),
                )
            }),
        )
        .route("/admin/session", post(session).delete(session))
        .route("/api/v1/admin", any(api_index))
        .route("/api/v1/admin/{*resource}", any(api))
        .layer(axum::middleware::map_response(security_headers))
        .with_state(app)
}

async fn security_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    for (name, value) in [
        ("cache-control", "no-store"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
        ),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
    ] {
        if !headers.contains_key(name) {
            headers.insert(name, HeaderValue::from_static(value));
        }
    }
    response
}

pub(super) struct Rejection(pub(super) Status, pub(super) &'static str);
pub(super) type Reply<T> = std::result::Result<T, Rejection>;

impl From<anyhow::Error> for Rejection {
    fn from(error: anyhow::Error) -> Self {
        tracing::error!(%error, "relay administration request failed");
        Rejection(Status::INTERNAL_SERVER_ERROR, "Internal server error")
    }
}

impl From<rusqlite::Error> for Rejection {
    fn from(error: rusqlite::Error) -> Self {
        anyhow::Error::from(error).into()
    }
}

impl From<serde_json::Error> for Rejection {
    fn from(error: serde_json::Error) -> Self {
        anyhow::Error::from(error).into()
    }
}

pub(super) fn invalid() -> Rejection {
    Rejection(Status::BAD_REQUEST, "Invalid request")
}
pub(super) fn missing() -> Rejection {
    Rejection(Status::NOT_FOUND, "Resource not found")
}
fn unauthorized() -> Rejection {
    Rejection(Status::UNAUTHORIZED, "Administrator credentials required")
}
pub(super) fn forbidden() -> Rejection {
    Rejection(Status::FORBIDDEN, "Permission denied")
}

pub(super) fn response(result: Reply<(Status, Value)>, request_id: &str) -> Response {
    let mut response = match result {
        Ok((status, payload)) => (status, Json(payload)).into_response(),
        Err(Rejection(status, message)) => (
            status,
            Json(json!({
                "error": {"code": status.as_u16(), "message": message}, "request_id": request_id
            })),
        )
            .into_response(),
    };
    response.headers_mut().insert(
        "x-request-id",
        HeaderValue::from_str(request_id).expect("hex request ID"),
    );
    if response.status() == Status::UNAUTHORIZED {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    }
    if response.status() == Status::TOO_MANY_REQUESTS {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
    }
    response
}

pub(super) fn input<T: DeserializeOwned>(data: &[u8]) -> Reply<T> {
    serde_json::from_slice(data).map_err(|_| invalid())
}

pub(super) async fn read_body(body: Body) -> Reply<Vec<u8>> {
    to_bytes(body, MAX_BODY)
        .await
        .map(|body| body.to_vec())
        .map_err(|_| Rejection(Status::PAYLOAD_TOO_LARGE, "Request body is too large"))
}

fn cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|part| {
            part.trim()
                .split_once('=')
                .filter(|(key, _)| *key == COOKIE)
                .map(|(_, value)| value)
        })
}

pub(super) fn credential(headers: &HeaderMap) -> Reply<(&str, bool)> {
    match headers.get(header::AUTHORIZATION) {
        Some(value) => {
            let (scheme, secret) = value
                .to_str()
                .ok()
                .and_then(|s| s.split_once(' '))
                .ok_or_else(unauthorized)?;
            if !scheme.eq_ignore_ascii_case("bearer") {
                return Err(unauthorized());
            }
            Ok((secret, false))
        }
        None => cookie(headers)
            .map(|token| (token, true))
            .ok_or_else(unauthorized),
    }
}

pub(super) fn same_origin(headers: &HeaderMap, origin: &str) -> bool {
    !origin.is_empty()
        && headers
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
            == Some(origin)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    secret: String,
    totp: Option<String>,
}

async fn panel(State(app): State<App>) -> Html<String> {
    let input = if app.admin.0.totp.is_some() {
        r#"<label>Authenticator code<input name="totp" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{6}" required></label>"#
    } else {
        ""
    };
    Html(include_str!("panel.html").replace("<!-- totp-input -->", input))
}

fn verify_bootstrap(
    admin: &Admin,
    db: &Connection,
    secret: &str,
    code: Option<&str>,
    target: &str,
    id: &str,
) -> Reply<()> {
    let now = event::now();
    let attempts: u32 = db.query_row(
        "SELECT count(*) FROM audit WHERE action='login' AND status=401 AND ts>?",
        [now.saturating_sub(60)],
        |row| row.get(0),
    )?;
    if attempts >= 15 {
        return Err(Rejection(
            Status::TOO_MANY_REQUESTS,
            "Try again in one minute",
        ));
    }
    let valid_secret = secret.len() == 64 && secret_matches(secret, &admin.0.bootstrap);
    if valid_secret {
        let verified = match &admin.0.totp {
            Some(totp) => totp.confirm(db, code, now)?,
            None => true,
        };
        if verified {
            return Ok(());
        }
    }
    audit(
        db,
        "anonymous",
        "login",
        target,
        id,
        Status::UNAUTHORIZED,
        Value::Null,
    )?;
    Err(unauthorized())
}

async fn swagger(State(app): State<App>, headers: HeaderMap) -> Response {
    let browser =
        cookie(&headers).and_then(|secret| authenticate(&app.admin.db(), secret, true).ok());
    if browser.is_none() {
        return axum::response::Redirect::to("/admin").into_response();
    }
    ([(header::CONTENT_SECURITY_POLICY,"default-src 'none'; script-src 'self' https://unpkg.com; style-src 'self' 'unsafe-inline' https://unpkg.com; connect-src 'self'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'")],
     Html(include_str!("swagger.html"))).into_response()
}

async fn session(State(app): State<App>, request: Request) -> Response {
    let request_id = match random_hex::<16>() {
        Ok(id) => id,
        Err(error) => return response(Err(error.into()), "unavailable"),
    };
    let result = if same_origin(request.headers(), &app.origin) {
        let (parts, body) = request.into_parts();
        let session_secret = cookie(&parts.headers).map(str::to_owned);
        let method = parts.method;
        let id = request_id.clone();
        async {
            let body = read_body(body).await?;
            tokio::task::spawn_blocking(move || -> Reply<String> {
                let db = app.admin.db();
                if method == Method::DELETE {
                    if let Some(secret) = session_secret {
                        db.execute("UPDATE credentials SET revoked_at=? WHERE digest=? AND browser=1 AND revoked_at IS NULL", params![event::now(), hash(&secret).as_slice()])?;
                    }
                    return Ok(format!("{COOKIE}=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Strict"));
                }
                let login: Login = input(&body)?;
                verify_bootstrap(&app.admin, &db, &login.secret, login.totp.as_deref(), "session", &id)?;
                let now = event::now();
                let tx = db.unchecked_transaction()?;
                tx.execute("DELETE FROM credentials WHERE browser=1 AND expires_at<=?", [now])?;
                if let Some(prior) = session_secret {
                    tx.execute("UPDATE credentials SET revoked_at=? WHERE digest=? AND browser=1 AND revoked_at IS NULL", params![now, hash(&prior).as_slice()])?;
                }
                let (session_id, secret) = issue(&tx, "Administrator", ALL_SCOPES, SESSION_SECONDS, true)?;
                audit(&tx, &session_id, "login", "session", &id, Status::OK, Value::Null)?;
                tx.commit()?;
                Ok(format!("{COOKIE}={secret}; Path=/; Max-Age={SESSION_SECONDS}; HttpOnly; Secure; SameSite=Strict"))
            }).await.map_err(anyhow::Error::from)?
        }.await
    } else {
        Err(forbidden())
    };
    match result {
        Ok(cookie) => {
            let mut response = response(Ok((Status::OK, json!({"ok": true}))), &request_id);
            response.headers_mut().insert(
                header::SET_COOKIE,
                HeaderValue::from_str(&cookie).expect("generated cookie"),
            );
            response
        }
        Err(error) => response(Err(error), &request_id),
    }
}

pub(super) struct Principal {
    pub(super) id: String,
    pub(super) scopes: Vec<String>,
}

pub(super) fn authenticate(db: &Connection, secret: &str, browser: bool) -> Reply<Principal> {
    if secret.len() != 64 {
        return Err(unauthorized());
    }
    let identity: Option<(String, String)> = db.query_row(
        "SELECT id,scopes FROM credentials WHERE digest=? AND browser=? AND revoked_at IS NULL AND expires_at>?",
        params![hash(secret).as_slice(), browser, event::now()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?;
    let (id, scopes) = identity.ok_or_else(unauthorized)?;
    Ok(Principal {
        id,
        scopes: serde_json::from_str(&scopes)?,
    })
}

fn issue(
    db: &Connection,
    label: &str,
    scopes: &[impl AsRef<str>],
    ttl: u32,
    browser: bool,
) -> Reply<(String, String)> {
    let id = random_hex::<16>()?;
    let secret = random_hex::<32>()?;
    let now = event::now();
    let scopes = serde_json::to_string(&scopes.iter().map(AsRef::as_ref).collect::<Vec<_>>())?;
    db.execute("INSERT INTO credentials (id,digest,label,scopes,created_at,expires_at,browser) VALUES (?,?,?,?,?,?,?)",
        params![id, hash(&secret).as_slice(), label, scopes, now, now.saturating_add(ttl), browser])?;
    Ok((id, secret))
}

pub(super) fn audit(
    db: &Connection,
    actor: &str,
    action: &str,
    target: &str,
    request_id: &str,
    status: Status,
    changes: Value,
) -> Reply<()> {
    db.execute("INSERT INTO audit (ts,actor,action,target,request_id,status,changes) VALUES (?,?,?,?,?,?,?)",
        params![event::now(), actor, action, target, request_id, status.as_u16(), changes.to_string()])?;
    Ok(())
}

async fn api_index(state: State<App>, request: Request) -> Response {
    api(state, Path(String::new()), request).await
}

async fn api(State(app): State<App>, Path(resource): Path<String>, request: Request) -> Response {
    let request_id = match random_hex::<16>() {
        Ok(id) => id,
        Err(error) => return response(Err(error.into()), "unavailable"),
    };
    let event_delete = resource.starts_with("events/") && request.method() == Method::DELETE
        || resource == "events/bulk-delete" && request.method() == Method::POST;
    if event_delete {
        return response(
            super::events::delete(app, request, resource, request_id.clone()).await,
            &request_id,
        );
    }
    let id = request_id.clone();
    let result = async {
        let (parts, body) = request.into_parts();
        let (secret, browser) = credential(&parts.headers)?;
        let mutation = !matches!(parts.method, Method::GET | Method::HEAD);
        if browser && mutation && !same_origin(&parts.headers, &app.origin) {
            return Err(forbidden());
        }
        let secret = secret.to_owned();
        let body = if mutation {
            read_body(body).await?
        } else {
            Vec::new()
        };
        tokio::task::spawn_blocking(move || -> Reply<_> {
            let mut db = app.admin.db();
            let actor = match authenticate(&db, &secret, browser) {
                Err(Rejection(Status::UNAUTHORIZED, _))
                    if !browser && parts.method == Method::POST && resource == "api-tokens" =>
                {
                    let code = parts
                        .headers
                        .get("x-admin-totp")
                        .and_then(|value| value.to_str().ok());
                    verify_bootstrap(&app.admin, &db, &secret, code, "api-tokens", &id)?;
                    Principal {
                        id: "bootstrap".into(),
                        scopes: ALL_SCOPES.iter().map(|scope| scope.to_string()).collect(),
                    }
                }
                result => result?,
            };
            let (scope, target) = route(&parts.method, &resource).ok_or_else(missing)?;
            if !actor.scopes.iter().any(|held| held == scope) {
                return Err(forbidden());
            }
            if mutation {
                let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                match update(&tx, &parts.method, target, &actor, &body, &app.store) {
                    Ok((status, payload, changes)) => {
                        audit(
                            &tx,
                            &actor.id,
                            parts.method.as_str(),
                            &resource,
                            &id,
                            status,
                            changes,
                        )?;
                        tx.commit()?;
                        Ok((status, payload))
                    }
                    Err(error) => {
                        drop(tx);
                        audit(
                            &db,
                            &actor.id,
                            parts.method.as_str(),
                            &resource,
                            &id,
                            error.0,
                            Value::Null,
                        )?;
                        Err(error)
                    }
                }
            } else {
                let result = read(&app, &db, target, parts.uri.query().unwrap_or_default())?;
                Ok((Status::OK, result))
            }
        })
        .await
        .map_err(anyhow::Error::from)?
    }
    .await;
    response(result, &request_id)
}

#[derive(Clone, Copy)]
enum Target<'a> {
    Index,
    Users,
    Requests,
    Invitations,
    Roles,
    Role(&'a str),
    Permissions,
    RateLimits(Option<&'a str>),
    Invitation(&'a str),
    User(&'a str),
    Permission(&'a str),
    Transition(&'a str, &'static str),
    Settings,
    Stats,
    History,
    Health,
    Info,
    Audit,
    Tokens,
    Token(&'a str, bool),
    Events,
    Event(&'a str),
    Reports,
    Report(&'a str),
    Retention,
    OpenApi,
}

fn route<'a>(method: &Method, resource: &'a str) -> Option<(&'static str, Target<'a>)> {
    let path = resource.split('/').collect::<Vec<_>>();
    Some(match (method, path.as_slice()) {
        (&Method::GET, [""]) => ("statistics:read", Target::Index),
        (&Method::GET, ["users"]) => ("users:read", Target::Users),
        (&Method::POST, ["users"]) => ("users:write", Target::Users),
        (&Method::GET, ["roles"]) => ("users:read", Target::Roles),
        (&Method::GET, ["roles", id]) => ("users:read", Target::Role(id)),
        (&Method::PUT | &Method::DELETE, ["roles", id]) => ("users:write", Target::Role(id)),
        (&Method::GET, ["rate-limits"]) => ("settings:read", Target::RateLimits(None)),
        (&Method::PUT, ["rate-limits"]) => ("settings:write", Target::RateLimits(None)),
        (&Method::GET, ["users", key, "rate-limits"]) => {
            ("users:read", Target::RateLimits(Some(key)))
        }
        (&Method::PUT, ["users", key, "rate-limits"]) => {
            ("users:write", Target::RateLimits(Some(key)))
        }
        (&Method::GET, ["permissions"]) => ("users:read", Target::Permissions),
        (&Method::GET, ["invitations"]) => ("users:read", Target::Invitations),
        (&Method::POST, ["invitations"]) => ("users:write", Target::Invitations),
        (&Method::DELETE, ["invitations", id]) => ("users:write", Target::Invitation(id)),
        (&Method::GET, ["membership-requests"]) => ("users:read", Target::Requests),
        (&Method::GET, ["users", key]) => ("users:read", Target::User(key)),
        (&Method::PATCH, ["users", key]) => ("users:write", Target::User(key)),
        (&Method::GET, ["users", key, "permissions"]) => ("users:read", Target::Permission(key)),
        (&Method::PUT, ["users", key, "permissions"]) => ("users:write", Target::Permission(key)),
        (&Method::POST, ["users", key, "suspend"]) => {
            ("users:write", Target::Transition(key, "suspended"))
        }
        (&Method::POST, ["users", key, "activate"]) => {
            ("users:write", Target::Transition(key, "active"))
        }
        (&Method::POST, ["users", key, "block"]) => {
            ("users:write", Target::Transition(key, "blocked"))
        }
        (&Method::POST, ["membership-requests", key, "approve"]) => {
            ("users:write", Target::Transition(key, "active"))
        }
        (&Method::POST, ["membership-requests", key, "reject"]) => {
            ("users:write", Target::Transition(key, "rejected"))
        }
        (&Method::GET, ["settings"]) => ("settings:read", Target::Settings),
        (&Method::PUT, ["settings"]) => ("settings:write", Target::Settings),
        (&Method::GET, ["statistics", "history"]) => ("statistics:read", Target::History),
        (&Method::GET, ["statistics"]) => ("statistics:read", Target::Stats),
        (&Method::GET, ["system", "health"]) => ("statistics:read", Target::Health),
        (&Method::GET, ["system", "info"]) => ("statistics:read", Target::Info),
        (&Method::GET, ["audit-logs"]) => ("audit:read", Target::Audit),
        (&Method::GET | &Method::POST, ["api-tokens"]) => ("tokens:manage", Target::Tokens),
        (&Method::POST, ["api-tokens", id, "revoke"]) => {
            ("tokens:manage", Target::Token(id, false))
        }
        (&Method::POST, ["api-tokens", id, "rotate"]) => ("tokens:manage", Target::Token(id, true)),
        (&Method::GET, ["events"]) => ("events:read", Target::Events),
        (&Method::GET, ["events", id]) => ("events:read", Target::Event(id)),
        (&Method::GET, ["reports"]) => ("events:read", Target::Reports),
        (&Method::PUT, ["reports", id]) => ("events:delete", Target::Report(id)),
        (&Method::GET, ["retention"]) => ("settings:read", Target::Retention),
        (&Method::PUT, ["retention"]) => ("settings:write", Target::Retention),
        (&Method::GET, ["openapi.json"]) => ("statistics:read", Target::OpenApi),
        _ => return None,
    })
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Page {
    limit: Option<u32>,
    offset: u32,
    status: Option<String>,
}

fn read(app: &App, db: &Connection, target: Target<'_>, query: &str) -> Reply<Value> {
    let fields =
        url::form_urlencoded::parse(query.as_bytes()).collect::<std::collections::HashMap<_, _>>();
    let page = Page {
        limit: fields
            .get("limit")
            .map(|s| s.parse())
            .transpose()
            .map_err(|_| invalid())?,
        offset: fields
            .get("offset")
            .map(|s| s.parse())
            .transpose()
            .map_err(|_| invalid())?
            .unwrap_or(0),
        status: fields.get("status").map(|s| s.to_string()),
    };
    let limit = page.limit.unwrap_or(50).clamp(1, 250);
    let offset = page.offset;
    Ok(match target {
        Target::Index => {
            json!({"service":"nostr.buzz Relay", "version":"v1", "specification":"/api/v1/admin/openapi.json"})
        }
        Target::OpenApi => serde_json::from_str(include_str!("openapi.json"))?,
        Target::Users | Target::Requests => {
            let status = if matches!(target, Target::Requests) {
                Some("pending")
            } else {
                page.status.as_deref()
            };
            let mut statement = db.prepare("SELECT pubkey,display_name,notes,status,created_at,approved_at,expires_at,can_read,can_publish,can_subscribe,can_search,can_sync,allowed_kinds,role
                FROM users WHERE (?1 IS NULL OR status=?1) ORDER BY pubkey LIMIT ?2 OFFSET ?3")?;
            let users = statement
                .query_map(params![status, limit, offset], Member::row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            json!({"items":users,"limit":limit,"offset":offset})
        }
        Target::User(key) | Target::Permission(key) => {
            let key = pubkey(key).map_err(|_| invalid())?;
            let user = Admin::member(db, &key)?.ok_or_else(missing)?;
            if matches!(target, Target::User(_)) {
                json!(user)
            } else {
                json!(user.permissions)
            }
        }
        Target::Roles => super::roles::list(db, limit, offset)?,
        Target::RateLimits(key) => json!(super::limits::get(db, key)?.1),
        Target::Role(id) => super::roles::get(db, super::roles::name(id)?)?.ok_or_else(missing)?,
        Target::Permissions => {
            json!({"protocol":["read","publish","subscribe","search","sync","kinds"],"administration":ALL_SCOPES})
        }
        Target::Invitations => super::membership::list(db, limit, offset)?,
        Target::Settings => {
            json!({"mode":Admin::mode(db)?,"registration_open":registration_open(db)?,"profile":super::profile::PublicProfile::from_db(db)?})
        }
        Target::Health => {
            db.query_row("SELECT mode FROM settings WHERE id=1", [], |r| {
                r.get::<_, String>(0)
            })?;
            app.store.read().map_err(anyhow::Error::from)?;
            json!({"status":"ready"})
        }
        Target::Info => json!({"service":"nostr.buzz Relay","version":env!("CARGO_PKG_VERSION")}),
        Target::Stats => super::observability::statistics(&app.admin, db, &app.store)?,
        Target::History => super::observability::history(db, limit, offset)?,
        Target::Audit => {
            let mut statement = db.prepare("SELECT id,ts,actor,action,target,request_id,status,changes FROM audit ORDER BY id DESC LIMIT ? OFFSET ?")?;
            let rows = statement.query_map(params![limit, offset], |row| Ok(json!({
                "id":row.get::<_,i64>(0)?, "timestamp":row.get::<_,u32>(1)?, "actor":row.get::<_,String>(2)?,
                "operation":row.get::<_,String>(3)?,"target":row.get::<_,String>(4)?,"request_id":row.get::<_,String>(5)?,
                "status":row.get::<_,u16>(6)?,"changes":serde_json::from_str::<Value>(&row.get::<_,String>(7)?).unwrap_or(Value::Null)
            })))?.collect::<rusqlite::Result<Vec<_>>>()?;
            json!({"items":rows,"limit":limit,"offset":offset})
        }
        Target::Tokens => {
            let mut statement = db.prepare("SELECT id,label,scopes,created_at,expires_at,revoked_at FROM credentials WHERE browser=0 ORDER BY created_at DESC,id LIMIT ? OFFSET ?")?;
            let rows = statement.query_map(params![limit,offset], |row| Ok(json!({
                "id":row.get::<_,String>(0)?, "label":row.get::<_,String>(1)?,
                "scopes":serde_json::from_str::<Value>(&row.get::<_,String>(2)?).unwrap_or(Value::Null),
                "created_at":row.get::<_,u32>(3)?,"expires_at":row.get::<_,u32>(4)?,"revoked_at":row.get::<_,Option<u32>>(5)?
            })))?.collect::<rusqlite::Result<Vec<_>>>()?;
            json!({"items":rows,"limit":limit,"offset":offset})
        }
        Target::Events => super::events::list(app, &fields, limit)?,
        Target::Event(id) => super::events::inspect(&app.store, id)?,
        Target::Reports => super::events::reports(app, db, fields, limit)?,
        Target::Retention => super::retention::get(db)?,
        _ => return Err(missing()),
    })
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct UserInput {
    pubkey: String,
    display_name: Option<String>,
    role: Option<String>,
    notes: Option<String>,
    expires_at: Option<Option<u32>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    mode: Mode,
    registration_open: Option<bool>,
    profile: Option<super::profile::PublicProfile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TokenInput {
    label: String,
    scopes: Vec<String>,
    ttl_seconds: u32,
}

pub(super) fn registration_open(db: &Connection) -> Reply<bool> {
    Ok(db.query_row(
        "SELECT registration_open FROM settings WHERE id=1",
        [],
        |row| row.get(0),
    )?)
}

fn update(
    db: &Connection,
    method: &Method,
    target: Target<'_>,
    actor: &Principal,
    body: &[u8],
    store: &Store,
) -> Reply<(Status, Value, Value)> {
    let mut status = Status::OK;
    let (result, changes) = match target {
        Target::Users => {
            let user: UserInput = input(body)?;
            let key = pubkey(&user.pubkey).map_err(|_| invalid())?;
            let (name, notes) = (
                user.display_name.unwrap_or_default(),
                user.notes.unwrap_or_default(),
            );
            check_profile(&name, &notes)?;
            let role = user.role.as_deref().unwrap_or("member");
            super::roles::exists(db, super::roles::name(role)?)?;
            if db.execute("INSERT OR IGNORE INTO users (pubkey,display_name,notes,status,created_at,expires_at,role) VALUES (?,?,?,'pending',?,?,?)",
                params![key,name,notes,event::now(),user.expires_at.flatten(),role])? == 0 {
                return Err(Rejection(Status::CONFLICT, "User already exists"));
            }
            status = Status::CREATED;
            (
                json!(Admin::member(db, &key)?),
                json!({"pubkey":key,"status":"pending"}),
            )
        }
        Target::User(key) => {
            let key = pubkey(key).map_err(|_| invalid())?;
            let patch: Value = input(body)?;
            let user: UserInput = serde_json::from_value(patch.clone()).map_err(|_| invalid())?;
            if patch.get("pubkey").is_some() {
                return Err(invalid());
            }
            let before = Admin::member(db, &key)?.ok_or_else(missing)?;
            let (name, notes) = (
                user.display_name.unwrap_or(before.display_name),
                user.notes.unwrap_or(before.notes),
            );
            check_profile(&name, &notes)?;
            let expires = if patch.get("expires_at").is_some() {
                user.expires_at.flatten()
            } else {
                before.expires_at
            };
            let role = user.role.as_deref().unwrap_or(&before.role);
            super::roles::exists(db, super::roles::name(role)?)?;
            db.execute(
                "UPDATE users SET display_name=?,notes=?,expires_at=?,role=? WHERE pubkey=?",
                params![name, notes, expires, role, key],
            )?;
            (
                json!(Admin::member(db, &key)?),
                json!({"expires_at":{"previous":before.expires_at,"new":expires},"role":{"previous":before.role,"new":role}}),
            )
        }
        Target::Permission(key) => {
            let key = pubkey(key).map_err(|_| invalid())?;
            let permissions: Permissions = input(body)?;
            if permissions
                .kinds
                .as_ref()
                .is_some_and(|kinds| kinds.len() > 256)
            {
                return Err(invalid());
            }
            let before = Admin::member(db, &key)?.ok_or_else(missing)?;
            db.execute("UPDATE users SET can_read=?,can_publish=?,can_subscribe=?,can_search=?,can_sync=?,allowed_kinds=? WHERE pubkey=?",
                params![permissions.read,permissions.publish,permissions.subscribe,permissions.search,permissions.sync,
                permissions.kinds.as_ref().map(serde_json::to_string).transpose()?,key])?;
            (
                json!(permissions),
                json!({"previous":before.permissions,"new":permissions}),
            )
        }
        Target::Transition(key, next) => {
            let key = pubkey(key).map_err(|_| invalid())?;
            let before = Admin::member(db, &key)?.ok_or_else(missing)?;
            let valid = match next {
                "active" => matches!(before.status.as_str(), "pending" | "suspended" | "active"),
                "suspended" => matches!(before.status.as_str(), "active" | "suspended"),
                "rejected" => matches!(before.status.as_str(), "pending" | "rejected"),
                "blocked" => true,
                _ => false,
            };
            if !valid {
                return Err(Rejection(Status::CONFLICT, "Invalid membership transition"));
            }
            db.execute("UPDATE users SET status=?1,approved_at=CASE WHEN ?1='active' THEN COALESCE(approved_at,?2) ELSE approved_at END WHERE pubkey=?3",
                params![next,event::now(),key])?;
            (
                json!(Admin::member(db, &key)?),
                json!({"previous":before.status,"new":next}),
            )
        }
        Target::RateLimits(key) => super::limits::save(db, key, input(body)?)?,
        Target::Report(id) => super::events::review_report(db, store, id, input(body)?)?,
        Target::Retention => super::retention::save(db, input(body)?)?,
        Target::Role(id) if method == Method::DELETE => super::roles::remove(db, id)?,
        Target::Role(id) => super::roles::save(db, id, input(body)?)?,
        Target::Invitations => {
            status = Status::CREATED;
            super::membership::issue(db, input(body)?)?
        }
        Target::Invitation(id) => (super::membership::revoke(db, id)?, Value::Null),
        Target::Settings => {
            let settings: Settings = input(body)?;
            let prior_profile = super::profile::PublicProfile::from_db(db)?;
            let previous = json!({"mode":Admin::mode(db)?,"registration_open":registration_open(db)?,"profile":prior_profile});
            let open = settings.registration_open.unwrap_or(registration_open(db)?);
            let profile = settings
                .profile
                .map(super::profile::PublicProfile::validated)
                .transpose()?
                .unwrap_or(prior_profile);
            db.execute(
                "UPDATE settings SET mode=?,registration_open=?,profile=? WHERE id=1",
                params![
                    settings.mode.as_str(),
                    open,
                    serde_json::to_string(&profile)?
                ],
            )?;
            let current = json!({"mode":settings.mode,"registration_open":open,"profile":profile});
            (current.clone(), json!({"previous":previous,"new":current}))
        }
        Target::Tokens if method == Method::POST => {
            let token: TokenInput = input(body)?;
            let label = token.label.trim();
            if label.is_empty()
                || label.len() > 120
                || !(60..=31_536_000).contains(&token.ttl_seconds)
                || token.scopes.is_empty()
                || token.scopes.len() > ALL_SCOPES.len()
            {
                return Err(invalid());
            }
            if !token
                .scopes
                .iter()
                .all(|scope| actor.scopes.contains(scope))
            {
                return Err(forbidden());
            }
            let (id, secret) = issue(db, label, &token.scopes, token.ttl_seconds, false)?;
            status = Status::CREATED;
            (
                json!({"id":id,"token":secret}),
                json!({"id":id,"label":label,"scopes":token.scopes,"ttl_seconds":token.ttl_seconds}),
            )
        }
        Target::Token(id, rotate) => {
            let now = event::now();
            let token: Option<(String,String,u32,Option<u32>)> = db.query_row("SELECT label,scopes,expires_at,revoked_at FROM credentials WHERE id=? AND browser=0",
                [id],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
            let (label, raw, expires, revoked) = token.ok_or_else(missing)?;
            let scopes: Vec<String> = serde_json::from_str(&raw)?;
            if !scopes.iter().all(|scope| actor.scopes.contains(scope)) {
                return Err(forbidden());
            }
            let payload = if rotate {
                if revoked.is_some() || expires <= now {
                    return Err(Rejection(Status::CONFLICT, "Token is inactive"));
                }
                let (new_id, secret) = issue(db, &label, &scopes, expires - now, false)?;
                json!({"id":new_id,"token":secret})
            } else {
                json!({"id":id,"revoked":true})
            };
            db.execute(
                "UPDATE credentials SET revoked_at=COALESCE(revoked_at,?) WHERE id=?",
                params![now, id],
            )?;
            (payload, json!({"id":id,"rotated":rotate}))
        }
        _ => return Err(missing()),
    };
    Ok((status, result, changes))
}

fn check_profile(name: &str, notes: &str) -> Reply<()> {
    if name.len() > 160 || notes.len() > 4000 {
        return Err(invalid());
    }
    Ok(())
}
