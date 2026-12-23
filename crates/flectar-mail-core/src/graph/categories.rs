//! Microsoft Graph "cats" (Outlook categories) for mail.
//! Definitions are pulled from `GET /me/cats` and stored per
//! account; messages carry their category display names in
//! `messages.graph_categories_json` (Graph `categories` field).

use crate::error::{CoreError, Result};
use crate::models::now_ms;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GraphCategory {
    pub id: i64,
    pub account_id: i64,
    pub graph_id: String,
    pub display_name: String,
    pub color: String,
}

#[derive(Clone, Debug, Deserialize)]
struct CatsPage {
    value: Vec<Cat>,
}

#[derive(Clone, Debug, Deserialize)]
struct Cat {
    id: String,
    #[serde(rename = "displayName")]
    display_name: String,
    #[serde(default)]
    color: String,
}

/// Fetch and upsert all categories for an account.
pub async fn sync_categories(
    db: &crate::db::Db,
    tokens: &crate::oauth::tokens::TokenProvider,
    account_id: i64,
    provider: crate::models::Provider,
) -> Result<Vec<GraphCategory>> {
    let token = tokens
        .access_token_for_scope(account_id, provider, "https://graph.microsoft.com/Mail.Read")
        .await?;
    let (status, body) = super::request_raw(
        crate::net::proxy::Owner::Account(account_id),
        reqwest::Method::GET,
        &token,
        "/me/cats",
        None,
        None,
    )
    .await?;
    if status >= 400 {
        return Err(CoreError::Network(format!("Graph /me/cats returned {status}")));
    }
    let page: CatsPage = serde_json::from_str(&body)
        .map_err(|e| CoreError::Network(format!("Graph /me/cats parse: {e}")))?;
    let now = now_ms();
    db.write(move |conn| {
        for cat in &page.value {
            conn.execute(
                "INSERT INTO graph_categories (account_id, graph_id, display_name, color, synced_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(account_id, graph_id) DO UPDATE SET
                    display_name = excluded.display_name,
                    color = excluded.color, synced_at = excluded.synced_at",
                params![account_id, cat.id, cat.display_name, cat.color, now],
            )?;
        }
        list(conn, account_id)
    })
    .await
}

pub fn list(conn: &Connection, account_id: i64) -> Result<Vec<GraphCategory>> {
    let mut stmt = conn.prepare(
        "SELECT id, account_id, graph_id, display_name, color FROM graph_categories
         WHERE account_id = ?1 ORDER BY display_name COLLATE NOCASE",
    )?;
    Ok(stmt
        .query_map([account_id], |r| {
            Ok(GraphCategory {
                id: r.get(0)?,
                account_id: r.get(1)?,
                graph_id: r.get(2)?,
                display_name: r.get(3)?,
                color: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn message_categories(conn: &Connection, message_id: i64) -> Result<Vec<String>> {
    let json: String = conn.query_row(
        "SELECT graph_categories_json FROM messages WHERE id = ?1",
        [message_id],
        |r| r.get(0),
    )?;
    Ok(serde_json::from_str(&json).unwrap_or_default())
}

pub fn set_message_categories(
    conn: &Connection,
    message_id: i64,
    names: Vec<String>,
) -> Result<()> {
    let json = serde_json::to_string(&names)?;
    conn.execute(
        "UPDATE messages SET graph_categories_json = ?2 WHERE id = ?1",
        params![message_id, json],
    )?;
    Ok(())
}
