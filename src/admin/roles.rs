use super::http::{Rejection, Reply, invalid, missing};
use super::*;
use axum::http::StatusCode as Status;
use serde_json::{Value, json};

pub(super) fn name(input: &str) -> Reply<&str> {
    if (1..=40).contains(&input.len())
        && input
            .bytes()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'-')
    {
        Ok(input)
    } else {
        Err(invalid())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RoleInput {
    label: String,
    permissions: Permissions,
}

pub(super) fn exists(db: &Connection, name: &str) -> Reply<()> {
    if get(db, name)?.is_none() {
        return Err(missing());
    }
    Ok(())
}

pub(super) fn get(db: &Connection, name: &str) -> Reply<Option<Value>> {
    let row = db
        .query_row(
            "SELECT label,built_in,permissions FROM roles WHERE name=?",
            [name],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    row.map(|(label,built_in,permissions)| -> Reply<Value> {
        Ok(json!({"name":name,"label":label,"built_in":built_in,"permissions":serde_json::from_str::<Permissions>(&permissions)?}))
    }).transpose()
}

pub(super) fn list(db: &Connection, limit: u32, offset: u32) -> Reply<Value> {
    let mut query =
        db.prepare("SELECT name FROM roles ORDER BY built_in DESC,name LIMIT ? OFFSET ?")?;
    let names = query
        .query_map(params![limit, offset], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let items = names
        .iter()
        .map(|name| get(db, name))
        .collect::<Reply<Vec<_>>>()?;
    Ok(json!({"items":items,"limit":limit,"offset":offset}))
}

pub(super) fn save(db: &Connection, id: &str, role: RoleInput) -> Reply<(Value, Value)> {
    let id = name(id)?;
    if role.label.trim().is_empty()
        || role.label.len() > 120
        || role
            .permissions
            .kinds
            .as_ref()
            .is_some_and(|kinds| kinds.len() > 256)
    {
        return Err(invalid());
    }
    let before = get(db, id)?;
    db.execute(
        "INSERT INTO roles(name,label,built_in,permissions) VALUES(?,?,0,?)
        ON CONFLICT(name) DO UPDATE SET label=excluded.label,permissions=excluded.permissions",
        params![id, role.label, serde_json::to_string(&role.permissions)?],
    )?;
    let after = get(db, id)?;
    Ok((json!(after), json!({"previous":before,"new":after})))
}

pub(super) fn remove(db: &Connection, id: &str) -> Reply<(Value, Value)> {
    let id = name(id)?;
    let role = get(db, id)?.ok_or_else(missing)?;
    if role["built_in"] == true
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM users WHERE role=?)",
            [id],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err(Rejection(
            Status::CONFLICT,
            "The role is assigned or built in",
        ));
    }
    db.execute("DELETE FROM roles WHERE name=?", [id])?;
    Ok((json!({"removed":true}), json!({"previous":role})))
}
