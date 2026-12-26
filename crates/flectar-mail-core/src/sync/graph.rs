//! Outlook mail through Microsoft Graph. The folder cursor and its message
//! page commit together so an interrupted pass can safely replay that page.

use super::{
    engine::{
        PauseEnd, PriorityFetchCmd, SERVER_SEARCH_PAGES, ServerHits, SyncCmd, SyncCtx, caught_up,
        check_interval, note_limit, set_state, set_state_error, set_throttled,
        wait_for_turn, wait_out_pause,
    },
    ingest::{self, Delivery, Importer},
    pacing,
};
use crate::{
    db::repo,
    error::{CoreError, Result},
    events::{CoreEvent, SyncProgress},
    graph::{graph_resource_url as url, validated_graph_url},
    mime::{self, ParsedHeaders},
    models::{
        AccountConfig, AccountSettings, Address, Importance, ServerSearchCursor, now_ms, roles,
    },
    net::proxy::Owner,
    oauth::providers::MS_GRAPH_DEFAULT_SCOPE,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::{Method, Response, StatusCode};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet, VecDeque},
    future::pending,
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::Instant,
};
use url::Url;

/// Keep header pages small enough to avoid Graph's large-page gateway timeouts.
const PAGE_SIZE: usize = 75;
/// Give a slow Graph response time to arrive without blocking a pass indefinitely.
const HTTP_TIMEOUT: Duration = Duration::from_secs(45);
/// Give Outlook a breather between pages during a cold mailbox backfill.
const BACKFILL_INTERVAL: Duration = Duration::from_secs(22);
/// Pages contain headers and previews. MIME needs room for base64 transfer encoding.
const PAGE_BYTES: usize = 16 * 1024 * 1024;
const MESSAGE_BYTES: usize = 64 * 1024 * 1024;
/// Match Gmail's limit for a single attachment opened on demand.
const ATTACHMENT_BYTES: usize = 25 * 1024 * 1024;

const FOLDER_FIELDS: &str =
    "id,displayName,parentFolderId,childFolderCount,unreadItemCount,totalItemCount";
// Graph messages carry category display names.
const MESSAGE_FIELDS: &str = "id,parentFolderId,internetMessageId,subject,from,toRecipients,ccRecipients,bccRecipients,receivedDateTime,sentDateTime,isRead,isDraft,flag,hasAttachments,bodyPreview,importance,categories";
const WELL_KNOWN: [(&str, &str, &str); 6] = [
    ("inbox", roles::INBOX, "INBOX"),
    ("drafts", roles::DRAFTS, "Drafts"),
    ("sentitems", roles::SENT, "Sent Items"),
    ("deleteditems", roles::TRASH, "Deleted Items"),
    ("junkemail", roles::SPAM, "Junk Email"),
    ("archive", roles::ARCHIVE, "Archive"),
];

async fn emit_sync_status(ctx: &SyncCtx, account_id: i64) {
    set_state(ctx, account_id, "idle").await
}

pub(crate) fn unsupported(operation: &str) -> CoreError {
    CoreError::Other(format!(
        "{operation} is not supported yet for Outlook Graph"
    ))
}

struct GraphMail<'a> {
    ctx: &'a SyncCtx,
    account: &'a AccountConfig,
}

impl GraphMail<'_> {
    async fn token(&self) -> Result<String> {
        self.check_pause()?;
        self.ctx
            .tokens
            .access_token_for_scope(
                self.account.id,
                self.account.provider,
                MS_GRAPH_DEFAULT_SCOPE,
            )
            .await
    }

    fn check_pause(&self) -> Result<()> {
        if let Some(pause) = self.ctx.pace.account(self.account.id).paused() {
            return Err(CoreError::RateLimited {
                service: "Outlook Graph".into(),
                kind: crate::error::LimitKind::Requests,
                retry_after: Some(pause.until.saturating_duration_since(Instant::now())),
                detail: pause.reason,
            });
        }
        Ok(())
    }

    async fn request(
        &self,
        method: Method,
        target: Url,
        token: &str,
        body: Option<(&str, String)>,
    ) -> Result<Response> {
        self.check_pause()?;
        let (target, client) =
            crate::graph::transport(Owner::Account(self.account.id), target, token)?;
        let mut request = client
            .request(method, target)
            .timeout(HTTP_TIMEOUT)
            .bearer_auth(token)
            .header(
                "Prefer",
                format!("IdType=\"ImmutableId\", odata.maxpagesize={PAGE_SIZE}"),
            );
        if let Some((mime, body)) = body {
            request = request
                .header(reqwest::header::CONTENT_TYPE, mime)
                .body(body);
        }
        self.ctx.pace.account(self.account.id).spend(1);
        let response = request
            .send()
            .await
            .map_err(|error| crate::graph::send_error(error.without_url()))?;
        let status = response.status();
        let retry_after = crate::net::retry_after::of(response.headers());
        if let Some(error) = crate::graph::throttled(
            status.as_u16(),
            retry_after,
            "Outlook mail request was throttled",
        ) {
            if let Some(pause) = note_limit(self.ctx, self.account.id, &error) {
                set_throttled(self.ctx, self.account.id, &pause).await;
            }
            return Err(error);
        }
        Ok(response)
    }

    async fn get<T: DeserializeOwned>(&self, target: Url, token: &str) -> Result<T> {
        read_json(checked(self.request(Method::GET, target, token, None).await?).await?).await
    }
}

async fn checked(response: Response) -> Result<Response> {
    let status = response.status();
    match status {
        _ if status.is_success() => Ok(response),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(CoreError::NeedsReauth),
        StatusCode::NOT_FOUND => Err(CoreError::NotFound("Outlook mail resource".into())),
        _ => {
            let body = crate::http_body::text(response, 16 * 1024, "Outlook Graph error")
                .await
                .unwrap_or_default();
            let error = format!(
                "Outlook Graph HTTP {status}: {}",
                crate::http_body::single_line_excerpt(&body, 512)
            );
            if status.is_server_error() {
                Err(CoreError::Network(error))
            } else {
                Err(CoreError::Other(error))
            }
        }
    }
}

async fn read_json<T: DeserializeOwned>(response: Response) -> Result<T> {
    let bytes = crate::http_body::bytes(response, PAGE_BYTES, "Outlook Graph JSON").await?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[derive(Deserialize)]
struct Page<T> {
    value: Vec<T>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
    #[serde(rename = "@odata.deltaLink")]
    delta: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteFolder {
    id: String,
    display_name: String,
    parent_folder_id: Option<String>,
    child_folder_count: u64,
    unread_item_count: i64,
    total_item_count: i64,
}

#[derive(Clone)]
struct Folder {
    id: i64,
    remote: String,
    role: Option<String>,
}

async fn discover_folders(api: &GraphMail<'_>, token: &str) -> Result<()> {
    // The aliases work in any mailbox language. Resolve them to opaque IDs
    // before walking the tree, so a similarly named custom folder stays custom.
    let mut special = HashMap::new();
    for (alias, role, name) in WELL_KNOWN {
        let mut target = url(&["me", "mailFolders", alias])?;
        target
            .query_pairs_mut()
            .append_pair("$select", FOLDER_FIELDS);
        match api.get::<RemoteFolder>(target, token).await {
            Ok(folder) => {
                special.insert(folder.id, (role, name));
            }
            Err(CoreError::NotFound(_)) if role != roles::INBOX => {}
            Err(error) => return Err(error),
        }
    }

    let mut collections = VecDeque::from([url(&["me", "mailFolders"])?]);
    let mut remote = Vec::new();
    let mut seen = HashSet::new();
    while let Some(mut target) = collections.pop_front() {
        target
            .query_pairs_mut()
            .append_pair("$select", FOLDER_FIELDS)
            .append_pair("$top", &PAGE_SIZE.to_string());
        let mut next = Some(target);
        while let Some(target) = next {
            let page: Page<RemoteFolder> = api.get(target, token).await?;
            next = page.next.as_deref().map(validated_graph_url).transpose()?;
            for folder in page.value {
                if !seen.insert(folder.id.clone()) {
                    continue;
                }
                if folder.child_folder_count != 0 {
                    collections.push_back(url(&["me", "mailFolders", &folder.id, "childFolders"])?);
                }
                remote.push(folder);
            }
        }
    }
    let account = api.account.id;
    api.ctx.db.write(move |conn| {
        let tx = conn.transaction()?;
        let mut parents = HashMap::<String, (i64, String)>::new();
        for folder in remote {
            let known = special.get(&folder.id).copied();
            let role = known.map(|(role, _)| role);
            let parent = folder.parent_folder_id.as_ref().and_then(|id| parents.get(id));
            let path = match (known, parent) {
                (Some((_, name)), _) => name.to_owned(),
                (_, Some((_, parent_path))) => format!("{parent_path} / {}", folder.display_name),
                _ => folder.display_name,
            };
            let existing: Option<(i64, String)> = tx.query_row(
                "SELECT id, path FROM folders WHERE account_id=?1 AND graph_id=?2",
                params![account, folder.id], |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?;
            let placeholder = role.map(|role| repo::folders::by_role(&tx, account, role))
                .transpose()?.flatten().filter(|_| existing.is_none());
            // A local Drafts/Sent placeholder can already contain mail. Keep
            // its row when attaching the mapping. Use the stored provider ID
            // to keep custom folders stable over a rename.
            let (id, path) = if let Some((id, old_path)) = existing {
                let changed = tx.execute(
                    "UPDATE OR IGNORE folders SET path=?2 WHERE id=?1", params![id, path],
                )?;
                (id, if changed == 0 { old_path } else { path })
            } else if let Some(folder) = placeholder {
                (folder.id, folder.path)
            } else {
                let mut unique = path.clone();
                let mut suffix = 2;
                while repo::folders::path_exists(&tx, account, &unique)? {
                    unique = format!("{path} ({suffix})");
                    suffix += 1;
                }
                let id = repo::folders::upsert(&tx, account, &unique, Some(" / "), role)?;
                (id, unique)
            };
            tx.execute(
                "UPDATE folders SET graph_id=?2, graph_cursor=CASE WHEN missing_on_server=1 THEN NULL ELSE graph_cursor END,
                     missing_on_server=0, can_create_children=0, can_rename=0, can_delete=0
                 WHERE id=?1",
                params![id, folder.id],
            )?;
            repo::folders::set_parent(&tx, id, parent.map(|(id, _)| *id))?;
            repo::folders::set_server_counts(&tx, id, Some(folder.total_item_count), Some(folder.unread_item_count))?;
            parents.insert(folder.id, (id, path));
        }
        for (id, remote) in tx.prepare(
            "SELECT id, graph_id FROM folders WHERE account_id=?1 AND graph_id IS NOT NULL AND missing_on_server=0"
        )?.query_map([account], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()? {
            if !seen.contains(&remote) {
                tx.execute("UPDATE folders SET missing_on_server=1 WHERE id=?1", [id])?;
                tx.execute("UPDATE messages SET graph_removed=1 WHERE folder_id=?1 AND graph_id IS NOT NULL", [id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }).await
}

fn folders(conn: &Connection, account: i64) -> Result<Vec<Folder>> {
    Ok(conn
        .prepare(
            "SELECT id, graph_id, role FROM folders WHERE account_id=?1 AND graph_id IS NOT NULL
         AND missing_on_server=0 ORDER BY COALESCE(role='inbox', 0) DESC, id",
        )?
        .query_map([account], |row| {
            Ok(Folder {
                id: row.get(0)?,
                remote: row.get(1)?,
                role: row.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Cursor {
    #[default]
    Start,
    List(String),
    Baseline(Option<String>),
    Changes {
        link: String,
        more: bool,
    },
}

fn load_cursor(conn: &Connection, folder: i64) -> Result<Cursor> {
    let cursor: Option<String> = conn.query_row(
        "SELECT graph_cursor FROM folders WHERE id=?1",
        [folder],
        |row| row.get(0),
    )?;
    Ok(cursor
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default())
}

fn save_cursor(conn: &Connection, folder: i64, cursor: &Cursor) -> Result<()> {
    conn.execute(
        "UPDATE folders SET graph_cursor=?2, backfill_done=?3 WHERE id=?1",
        params![
            folder,
            serde_json::to_string(cursor)?,
            matches!(cursor, Cursor::Changes { .. })
        ],
    )?;
    Ok(())
}

fn messages_url(folder: &str, delta: bool, paging_token: Option<&str>) -> Result<Url> {
    let mut target = url(&["me", "mailFolders", folder, "messages"])?;
    if delta {
        target
            .path_segments_mut()
            .expect("Graph HTTPS URL")
            .push("delta");
    }
    target
        .query_pairs_mut()
        .append_pair(
            "$select",
            &if folder == "sentitems" {
                format!("{MESSAGE_FIELDS},internetMessageHeaders")
            } else {
                MESSAGE_FIELDS.to_owned()
            },
        )
        .append_pair("$top", &PAGE_SIZE.to_string());
    if let Some(token) = paging_token {
        target.query_pairs_mut().append_pair("$skiptoken", token);
    }
    Ok(target)
}

// A previous projection requested a field that Graph rejects with HTTP 400.
// Restart only that enumeration. Graph's paging tokens must remain opaque.
fn message_link(link: &str) -> Result<Option<Url>> {
    let target = validated_graph_url(link)?;
    let obsolete = target.query_pairs().any(|(key, value)| {
        key.eq_ignore_ascii_case("$select")
            && value
                .split(',')
                .any(|field| field.trim().eq_ignore_ascii_case("catIds"))
    });
    Ok((!obsolete).then_some(target))
}

fn folder_request(remote: &str, current: Cursor) -> Result<(Cursor, Url)> {
    let target = match &current {
        Cursor::Start => messages_url(remote, false, None)?,
        Cursor::Baseline(None) => messages_url(remote, true, None)?,
        Cursor::List(link) | Cursor::Baseline(Some(link)) | Cursor::Changes { link, .. } => {
            let Some(target) = message_link(link)? else {
                return Ok((Cursor::Start, messages_url(remote, false, None)?));
            };
            target
        }
    };
    Ok((current, target))
}

async fn sync_folder(
    api: &GraphMail<'_>,
    token: &str,
    folder: Folder,
    live_since: i64,
) -> Result<bool> {
    let id = folder.id;
    let current = api.ctx.db.read(move |conn| load_cursor(conn, id)).await?;
    let remote = WELL_KNOWN
        .iter()
        .find(|(_, role, _)| Some(*role) == folder.role.as_deref())
        .map_or(folder.remote.as_str(), |(alias, _, _)| *alias);
    let (current, target) = folder_request(remote, current)?;
    let response = api.request(Method::GET, target, token, None).await?;
    if response.status() == StatusCode::GONE {
        api.ctx
            .db
            .write(move |conn| save_cursor(conn, id, &Cursor::Start))
            .await?;
        return Ok(false);
    }
    let page: Page<Value> = read_json(checked(response).await?).await?;
    // List Messages normally only returns nextLink. Only a completed delta
    // enumeration has a durable change checkpoint.
    let next = match (page.delta, page.next) {
        (Some(link), None) => Cursor::Changes { link, more: false },
        (None, Some(link)) => match current {
            Cursor::Start | Cursor::List(_) => Cursor::List(link),
            Cursor::Baseline(_) => Cursor::Baseline(Some(link)),
            Cursor::Changes { .. } => Cursor::Changes { link, more: true },
        },
        (None, None) if matches!(current, Cursor::Start | Cursor::List(_)) => {
            Cursor::Baseline(None)
        }
        _ => {
            return Err(CoreError::Network(
                "Outlook Graph returned an incomplete delta page".into(),
            ));
        }
    };
    if let Cursor::Changes { link, .. } | Cursor::List(link) | Cursor::Baseline(Some(link)) = &next
    {
        validated_graph_url(link)?;
    }
    let done = matches!(next, Cursor::Changes { more: false, .. });
    let initial_baseline = matches!(current, Cursor::Baseline(None));
    let live =
        matches!(current, Cursor::Changes { .. }) && folder.role.as_deref() == Some(roles::INBOX);
    let account = api.account.id;
    let changes = api.ctx.db.write(move |conn| {
        let tx = conn.transaction()?;
        if initial_baseline {
            // Keep stale rows visible until reconciliation finishes. Replayed
            // rows clear this marker, including ones moved to another folder.
            tx.execute("UPDATE messages SET graph_removed=1 WHERE folder_id=?1 AND graph_id IS NOT NULL", [id])?;
        }
        let changes = store_page(&tx, account, &folder, page.value, live.then_some(live_since))?;
        save_cursor(&tx, id, &next)?;
        tx.commit()?;
        Ok(changes)
    }).await?;
    changes.emit(api.ctx, account);
    Ok(done)
}

#[derive(Default)]
struct Changes {
    ids: Vec<i64>,
    threads: BTreeSet<i64>,
    fresh: Vec<i64>,
}

impl Changes {
    fn emit(self, ctx: &SyncCtx, account_id: i64) {
        if !self.threads.is_empty() {
            ctx.bus.emit(CoreEvent::MailUpdated {
                thread_ids: self.threads.into_iter().collect(),
            });
        }
        if !self.fresh.is_empty() {
            ctx.bus.emit(CoreEvent::MailNew {
                account_id,
                thread_ids: self.fresh,
            });
        }
    }
}

fn string<'a>(message: &'a Value, key: &str) -> Option<&'a str> {
    message[key].as_str().filter(|value| !value.is_empty())
}

fn address(value: &Value) -> Option<Address> {
    let address = &value["emailAddress"];
    Some(Address {
        email: string(address, "address")?.to_owned(),
        name: string(address, "name").map(str::to_owned),
    })
}

fn timestamp(resource: &Value, property: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(string(resource, property)?)
        .ok()
        .map(|date| date.timestamp_millis())
}

fn headers(resource: &Value) -> ParsedHeaders {
    let recipients = |key: &str| {
        resource[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(address)
            .collect()
    };
    ParsedHeaders {
        message_id: string(resource, "internetMessageId")
            .map(|id| id.trim_matches(['<', '>']).to_owned()),
        subject: string(resource, "subject").unwrap_or_default().to_owned(),
        from: address(&resource["from"]),
        to: recipients("toRecipients"),
        cc: recipients("ccRecipients"),
        bcc: recipients("bccRecipients"),
        date_ms: timestamp(resource, "sentDateTime"),
        importance: match string(resource, "importance") {
            Some("high") => Importance::High,
            Some("low") => Importance::Low,
            _ => Importance::Normal,
        },
        ..Default::default()
    }
}

fn store_page(
    conn: &Connection,
    account: i64,
    folder: &Folder,
    page: Vec<Value>,
    live_since: Option<i64>,
) -> Result<Changes> {
    let mut importer = Importer::new(conn, account)?;
    let mut changes = Changes::default();
    for resource in page {
        let remote = string(&resource, "id")
            .ok_or_else(|| CoreError::Network("Outlook message is missing its ID".into()))?;
        if resource.get("@removed").is_some() {
            conn.execute(
                "UPDATE messages SET graph_removed=1 WHERE account_id=?1 AND graph_id=?2 AND folder_id=?3",
                params![account, remote, folder.id],
            )?;
            continue;
        }
        // A move can appear as a deletion in the old folder and a change in
        // the new one. Only apply upserts to their current server folder.
        if string(&resource, "parentFolderId").is_some_and(|parent| parent != folder.remote) {
            continue;
        }
        let received = timestamp(&resource, "receivedDateTime");
        let seen = resource["isRead"].as_bool();
        let flagged = string(&resource["flag"], "flagStatus").map(|flag| flag == "flagged");
        let draft = resource["isDraft"].as_bool();
        let files = resource["hasAttachments"].as_bool();
        let preview = string(&resource, "bodyPreview");
        // An omitted field in a partial change keeps the cached names.
        // An explicitly empty array means the user removed every category.
        let categories = resource["categories"]
            .as_array()
            .map(|values| {
                serde_json::to_string(&values.iter().filter_map(Value::as_str).collect::<Vec<_>>())
            })
            .transpose()?;
        let mut existing: Option<(i64, Option<i64>)> = conn
            .query_row(
                "SELECT id, thread_id FROM messages WHERE account_id=?1 AND graph_id=?2",
                params![account, remote],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if existing.is_none() && folder.role.as_deref() == Some(roles::SENT) {
            let submission_id = resource["internetMessageHeaders"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|header| {
                    string(header, "name")
                        .is_some_and(|name| name.eq_ignore_ascii_case(mime::SUBMISSION_ID_HEADER))
                })
                .and_then(|header| string(header, "value"));
            if let Some(submission_id) = submission_id
                && let Some(sent) = repo::messages::outgoing_sent_adoption_candidate(
                    conn,
                    account,
                    folder.id,
                    submission_id,
                )?
                && sent.folder_id == Some(folder.id)
                && conn.execute(
                    "UPDATE messages SET graph_id=?2 WHERE id=?1 AND graph_id IS NULL",
                    params![sent.id, remote],
                )? != 0
            {
                existing = Some((sent.id, sent.thread_id));
            }
        }
        if let Some((id, thread)) = existing {
            conn.execute("UPDATE messages SET graph_removed=0 WHERE id=?1", [id])?;
            if !repo::actions::has_pending_for_message(conn, id)? {
                conn.execute(
                    "UPDATE messages SET folder_id=?2, is_read=COALESCE(?3,is_read),
                         is_starred=COALESCE(?4,is_starred), is_draft=COALESCE(?5,is_draft),
                         has_attachments=CASE WHEN body_state='cached' THEN has_attachments ELSE COALESCE(?6,has_attachments) END,
                         snippet=CASE WHEN body_state='cached' THEN snippet ELSE COALESCE(?7,snippet) END,
                         graph_categories_json=COALESCE(?8,graph_categories_json)
                     WHERE id=?1",
                    params![
                        id, folder.id, seen, flagged, draft, files, preview,
                        categories
                    ],
                )?;
                changes.threads.extend(thread);
            }
            continue;
        }
        // The earlier copy of a draft saved here, or of one sent, which goes.
        if draft == Some(true) {
            let leaving: bool = conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM pending_actions
                   WHERE account_id = ?1 AND kind = 'delete_draft'
                     AND state IN ('pending', 'inflight')
                     AND json_extract(payload, '$.graphId') = ?2)",
                params![account, remote],
                |row| row.get(0),
            )?;
            if leaving {
                continue;
            }
        }
        let headers = headers(&resource);
        let delivery = Delivery {
            folder_id: folder.id,
            folder_role: folder.role.as_deref(),
            uid: None,
            received_ms: received,
            seen: seen.unwrap_or(false),
            flagged: flagged.unwrap_or(false),
            draft: draft.unwrap_or(false),
            has_attachments: files.unwrap_or(false),
            size: None,
            receipt_handled: false,
        };
        let imported = importer.insert(conn, &headers, &delivery)?;
        let id = imported.message_id;
        conn.execute(
            "UPDATE messages SET graph_id=?2, snippet=?3, graph_categories_json=?4 WHERE id=?1",
            params![
                id,
                remote,
                preview.unwrap_or_default(),
                categories.as_deref().unwrap_or("[]")
            ],
        )?;
        repo::search::index_message(conn, id)?;
        importer.learn_contacts(conn, &headers, &imported)?;
        importer.announce(
            conn,
            &imported,
            live_since
                .zip(received)
                .is_some_and(|(since, received)| received >= since),
        )?;
        changes.ids.push(id);
    }
    let (threads, fresh) = importer.finish(conn)?;
    changes.threads.extend(threads);
    changes.fresh = fresh;
    for &thread in &changes.threads {
        repo::threads::recompute(conn, thread)?;
    }
    Ok(changes)
}

async fn reconcile_removals(api: &GraphMail<'_>) -> Result<()> {
    let account = api.account.id;
    let changes =
        api.ctx
            .db
            .write(move |conn| {
                let tx = conn.transaction()?;
                let rows = tx.prepare(
            "SELECT id, thread_id FROM messages WHERE account_id=?1 AND graph_removed=1"
        )?.query_map([account], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
                let mut changes = Changes::default();
                for (id, thread) in rows {
                    if !repo::actions::has_pending_for_message(&tx, id)? {
                        repo::messages::delete(&tx, id)?;
                        changes.threads.extend(thread);
                    }
                }
                for &thread in &changes.threads {
                    repo::threads::recompute(&tx, thread)?;
                }
                tx.commit()?;
                Ok(changes)
            })
            .await?;
    changes.emit(api.ctx, account);
    Ok(())
}

async fn fetch_body(api: &GraphMail<'_>, id: i64) -> Result<()> {
    let account = api.account.id;
    let remote: Option<String> = api
        .ctx
        .db
        .read(move |conn| {
            Ok(conn.query_row(
            "SELECT graph_id FROM messages WHERE account_id=?1 AND id=?2 AND body_state<>'cached'",
            params![account, id], |row| row.get(0),
        ).optional()?.flatten())
        })
        .await?;
    let Some(remote) = remote else {
        return Ok(());
    };
    let result = download_body(api, id, &remote).await;
    if result.is_err() {
        api.ctx
            .db
            .write(move |conn| repo::messages::cancel_body_fetch(conn, id))
            .await?;
    }
    result
}

pub(crate) async fn download_original(
    ctx: &SyncCtx,
    account: &AccountConfig,
    remote: &str,
) -> Result<Vec<u8>> {
    let api = GraphMail { ctx, account };
    let token = api.token().await?;
    // The message's MIME contains the body and attachment part IDs together.
    // This keeps inline images, embedded messages and calendar parts intact.
    let response = checked(
        api.request(
            Method::GET,
            url(&["me", "messages", remote, "$value"])?,
            &token,
            None,
        )
        .await?,
    )
    .await?;
    crate::http_body::bytes(response, MESSAGE_BYTES, "Outlook message MIME").await
}

async fn download_body(api: &GraphMail<'_>, id: i64, remote: &str) -> Result<()> {
    let account = api.account.id;
    let raw = download_original(api.ctx, api.account, remote).await?;
    let parsed = ingest::parse_or_text(&raw);
    let calendars = ingest::calendar_parts(&parsed);
    let path = api
        .ctx
        .paths
        .mail_dir(account)
        .join(format!("{id}.graph.eml"));
    crate::file_io::write_atomic(&path, &raw, "Outlook message cache").await?;
    let raw_path = path.to_string_lossy().into_owned();
    let remote = remote.to_owned();
    let changes = api.ctx.db.write(move |conn| {
        let tx = conn.transaction()?;
        let thread = tx.query_row(
            "SELECT thread_id FROM messages WHERE id=?1 AND account_id=?2 AND graph_id=?3 AND body_state<>'cached'",
            params![id, account, remote], |row| row.get::<_, Option<i64>>(0),
        ).optional()?;
        let Some(thread) = thread else { return Ok(None); };
        let mut changes = Changes::default();
        changes.threads.extend(ingest::store_body(&tx, id, &raw_path, &parsed)?);
        changes.fresh.extend(crate::rules::resume(&tx, id)?
            .filter(|resumed| resumed.announced).map(|resumed| resumed.thread_id));
        if let Some(thread) = thread {
            repo::threads::recompute(&tx, thread)?;
            changes.threads.insert(thread);
        }
        tx.commit()?;
        Ok(Some(changes))
    }).await?;
    if let Some(changes) = changes {
        changes.emit(api.ctx, account);
        ingest::store_calendar_events(
            api.ctx,
            account,
            vec![(id, calendars)],
            ingest::Arrival::Received,
        )
        .await?;
    }
    Ok(())
}

async fn fetch_attachment(api: &GraphMail<'_>, id: i64) -> Result<Vec<u8>> {
    let account = api.account.id;
    let (remote, attachment, part): (String, Option<String>, Option<String>) = api
        .ctx
        .db
        .read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT m.graph_id, a.provider_attachment_id, a.part_id
                 FROM attachments a JOIN messages m ON m.id=a.message_id
                 WHERE a.id=?1 AND m.account_id=?2 AND m.graph_id IS NOT NULL",
                    params![id, account],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?
                .ok_or_else(|| CoreError::NotFound(format!("Outlook attachment {id}")))?)
        })
        .await?;
    let bytes = if let Some(attachment) = attachment {
        let token = api.token().await?;
        let target = url(&[
            "me",
            "messages",
            &remote,
            "attachments",
            &attachment,
            "$value",
        ])?;
        let response = checked(api.request(Method::GET, target, &token, None).await?).await?;
        crate::http_body::bytes(response, ATTACHMENT_BYTES, "Outlook attachment").await?
    } else {
        let part =
            part.ok_or_else(|| CoreError::NotFound("Outlook MIME attachment part".into()))?;
        let token = api.token().await?;
        let target = url(&["me", "messages", &remote, "$value"])?;
        let response = checked(api.request(Method::GET, target, &token, None).await?).await?;
        let raw =
            crate::http_body::bytes(response, MESSAGE_BYTES, "Outlook attachment MIME").await?;
        mime::extract_attachment(&raw, &part)?.0
    };
    if bytes.len() > ATTACHMENT_BYTES {
        return Err(CoreError::ResponseTooLarge {
            context: "Outlook attachment",
            max_bytes: ATTACHMENT_BYTES,
        });
    }
    Ok(bytes)
}

fn search_query(tree: &crate::search::Expr) -> Result<String> {
    use crate::search::{Expr, Filter};
    let quoted = |value: &str| format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""));
    Ok(match tree {
        Expr::Text(text) => match text.column {
            Some(column @ ("subject" | "body")) => format!("{column}:{}", quoted(&text.words)),
            _ => quoted(&text.words),
        },
        Expr::Filter(Filter::From(value)) => format!("from:{}", quoted(value)),
        Expr::Filter(Filter::To(value)) => format!("to:{}", quoted(value)),
        Expr::Filter(Filter::HasAttachment) => "hasAttachments:true".into(),
        Expr::Filter(Filter::Filename(name)) => format!("attachment:{}", quoted(name)),
        Expr::Not(inner) => format!("NOT ({})", search_query(inner)?),
        Expr::And(parts) | Expr::Or(parts) => {
            let join = if matches!(tree, Expr::And(_)) {
                " AND "
            } else {
                " OR "
            };
            format!(
                "({})",
                parts
                    .iter()
                    .map(search_query)
                    .collect::<Result<Vec<_>>>()?
                    .join(join)
            )
        }
        _ => return Err(unsupported("This server search filter")),
    })
}

fn search_url(query: &str, limit: usize, link: Option<&str>) -> Result<Url> {
    if let Some(link) = link
        && let Some(target) = message_link(link)?
    {
        return Ok(target);
    }
    let mut target = url(&["me", "messages"])?;
    target
        .query_pairs_mut()
        .append_pair("$search", &format!("\"{query}\""))
        .append_pair("$select", MESSAGE_FIELDS)
        .append_pair("$top", &limit.clamp(1, PAGE_SIZE).to_string());
    Ok(target)
}

async fn search(
    api: &GraphMail<'_>,
    tree: &crate::search::Expr,
    cursor: ServerSearchCursor,
    limit: usize,
) -> Result<ServerHits> {
    let query = search_query(tree)?;
    let token = api.token().await?;
    let account = api.account.id;
    let mut target = search_url(&query, limit, cursor.page_token.as_deref())?;
    for _ in 0..SERVER_SEARCH_PAGES {
        let page: Page<Value> = api.get(target, &token).await?;
        let next = page.next.as_deref().map(validated_graph_url).transpose()?;
        let changes = api
            .ctx
            .db
            .write(move |conn| {
                let tx = conn.transaction()?;
                let mut changes = Changes::default();
                let folders: HashMap<_, _> = folders(&tx, account)?
                    .into_iter()
                    .map(|folder| (folder.remote.clone(), folder))
                    .collect();
                for message in page.value {
                    if let Some(folder) =
                        string(&message, "parentFolderId").and_then(|id| folders.get(id))
                    {
                        let stored = store_page(&tx, account, folder, vec![message], None)?;
                        changes.ids.extend(stored.ids);
                        changes.threads.extend(stored.threads);
                    }
                }
                tx.commit()?;
                Ok(changes)
            })
            .await?;
        let message_ids = changes.ids.clone();
        changes.emit(api.ctx, account);
        if !message_ids.is_empty() || next.is_none() {
            return Ok(ServerHits {
                message_ids,
                next: page.next.map(|link| ServerSearchCursor {
                    page_token: Some(link),
                    ..Default::default()
                }),
            });
        }
        target = next.expect("search continues");
    }
    Ok(ServerHits {
        message_ids: Vec::new(),
        next: Some(ServerSearchCursor {
            page_token: Some(target.into()),
            ..Default::default()
        }),
    })
}

fn recipient(address: &Address) -> Value {
    json!({ "emailAddress": { "address": address.email, "name": address.name.as_deref().unwrap_or_default() } })
}

/// Use Graph's JSON form where it can represent the draft. MIME keeps reply
/// headers and multipart signatures intact.
fn send_json(raw: &[u8], submission_id: &str) -> Result<Option<Value>> {
    let Some(mut message) = json_message(raw, 0)? else {
        return Ok(None);
    };
    message["internetMessageHeaders"] = json!([
        { "name": mime::SUBMISSION_ID_HEADER, "value": submission_id }
    ]);
    Ok(Some(json!({ "message": message, "saveToSentItems": true })))
}

fn json_message(raw: &[u8], depth: usize) -> Result<Option<Value>> {
    use mail_parser::MimeHeaders;
    // Deeply nested messages go out as their original MIME.
    if depth == 4 {
        return Ok(None);
    }
    let parsed = mime::parse_message(raw)?;
    let headers = &parsed.headers;
    let message = mail_parser::MessageParser::default()
        .parse(raw)
        .ok_or_else(|| CoreError::Mime("invalid Outlook submission MIME".into()))?;
    if !headers.references.is_empty()
        || !headers.receipt_to.is_empty()
        || message.header("Reply-To").is_some()
        || message.header("In-Reply-To").is_some()
        || message
            .content_type()
            .is_some_and(|ctype| matches!(ctype.c_subtype.as_deref(), Some("signed" | "encrypted")))
    {
        return Ok(None);
    }
    let (content_type, content) = if let Some(html) = message.body_html(0) {
        ("HTML", html)
    } else {
        ("Text", message.body_text(0).unwrap_or_default())
    };
    let mut attachments = Vec::new();
    for part in &parsed.attachments {
        let (bytes, name) = mime::extract_attachment(raw, &part.part_id)?;
        let name = name
            .as_deref()
            .or(part.filename.as_deref())
            .unwrap_or("attachment");
        let mime_type = part
            .mime_type
            .as_deref()
            .unwrap_or("application/octet-stream");
        if mime::is_message_type(mime_type) {
            let Some(mut item) = json_message(&bytes, depth + 1)? else {
                return Ok(None);
            };
            item["@odata.type"] = json!("#microsoft.graph.message");
            attachments.push(json!({
                "@odata.type": "#microsoft.graph.itemAttachment", "name": name, "item": item,
            }));
        } else {
            attachments.push(json!({
                "@odata.type": "#microsoft.graph.fileAttachment",
                "name": name,
                "contentType": mime_type,
                "contentBytes": STANDARD.encode(bytes),
                "isInline": part.is_inline,
                "contentId": part.content_id,
            }));
        }
    }
    Ok(Some(json!({
        "from": headers.from.as_ref().map(recipient),
        "subject": headers.subject,
        "importance": headers.importance,
        "body": { "contentType": content_type, "content": content },
        "toRecipients": headers.to.iter().map(recipient).collect::<Vec<_>>(),
        "ccRecipients": headers.cc.iter().map(recipient).collect::<Vec<_>>(),
        "bccRecipients": headers.bcc.iter().map(recipient).collect::<Vec<_>>(),
        "attachments": attachments,
    })))
}

const UNCERTAIN: &str =
    "Outlook may have accepted this message. Check Sent Items before sending it again.";

async fn submit(api: &GraphMail<'_>, action: &repo::actions::PendingAction) -> Result<()> {
    let ctx = api.ctx;
    let account = api.account.id;
    let id = action.id;
    let draft = action.payload["draftId"]
        .as_i64()
        .or(action.message_id)
        .ok_or_else(|| CoreError::Other("Outlook send action has no draft".into()))?;
    ctx.db
        .read(move |conn| {
            let detail = repo::messages::detail(conn, draft)?;
            if detail.account_id != account || !detail.is_draft {
                return Err(CoreError::NotFound(format!("Outlook draft {draft}")));
            }
            Ok(())
        })
        .await?;
    let outgoing = crate::queue::build_outgoing(&ctx.db, &ctx.paths, account, draft).await?;
    if outgoing.recipients.is_empty() {
        return Err(CoreError::Other("Outlook send requires a recipient".into()));
    }
    let submission_id = outgoing.message_id.trim_matches(['<', '>']).to_owned();
    let raw = crate::mail_security::protect_draft(
        &ctx.db,
        account,
        draft,
        outgoing.raw,
        outgoing.security_recipients,
    )
    .await?;
    let payload = match send_json(&raw, &submission_id)? {
        Some(json) => ("application/json", json.to_string()),
        None => ("text/plain", STANDARD.encode(&raw)),
    };
    let token = api.token().await?;
    let target = url(&["me", "sendMail"])?;
    let path = ctx
        .paths
        .mail_dir(account)
        .join(format!("{draft}.outgoing.eml"));
    crate::file_io::write_atomic(&path, &raw, "Outlook outgoing MIME snapshot").await?;
    let path = path.to_string_lossy().into_owned();
    // Persist the ambiguity boundary before POST. A crash or lost response
    // cannot silently submit the same message twice.
    ctx.db
        .write_durable(move |tx| repo::actions::note_end_of_data(tx, id))
        .await?;
    match api
        .request(Method::POST, target, &token, Some(payload))
        .await
    {
        Ok(response) if response.status().is_success() => {}
        Ok(response)
            if !response.status().is_server_error() && !response.status().is_redirection() =>
        {
            let error = checked(response)
                .await
                .err()
                .expect("Graph refused sendMail");
            ctx.db
                .write_durable(move |tx| repo::actions::forget_end_of_data(tx, id))
                .await?;
            return Err(error);
        }
        Err(error @ CoreError::RateLimited { .. }) => {
            ctx.db
                .write_durable(move |tx| repo::actions::forget_end_of_data(tx, id))
                .await?;
            return Err(error);
        }
        other => {
            match other {
                Ok(response) => {
                    tracing::warn!(account, action_id=id, status=%response.status(), "Outlook send outcome uncertain")
                }
                Err(error) => {
                    tracing::warn!(account, action_id=id, %error, "Outlook send outcome uncertain")
                }
            }
            return Err(CoreError::SendUncertain(UNCERTAIN.into()));
        }
    }
    let (thread, staged) = ctx.db.write_durable(move |tx| {
        let sent = match repo::folders::by_role(tx, account, roles::SENT)? {
            Some(folder) => folder.id,
            None => repo::folders::upsert(tx, account, "Sent Items", Some(" / "), Some(roles::SENT))?,
        };
        // Its copy in the Outlook Drafts folder goes now that it went out.
        let server_draft: Option<String> = tx.query_row(
            "SELECT graph_id FROM messages WHERE id=?1",
            [draft],
            |row| row.get(0),
        )?;
        if let Some(server_draft) = server_draft {
            repo::actions::enqueue(
                tx,
                account,
                "delete_draft",
                None,
                None,
                &json!({ "graphId": server_draft }),
                None,
            )?;
        }
        tx.execute(
            "UPDATE messages SET folder_id=?2, message_id=?3, raw_path=?4, graph_id=NULL,
                 graph_removed=0, is_draft=0, is_outgoing=1, is_read=1, date=?5 WHERE id=?1",
            params![draft, sent, submission_id, path, now_ms()],
        )?;
        tx.execute("DELETE FROM drafts_meta WHERE message_id=?1", [draft])?;
        let staged = repo::messages::take_draft_attachment_paths(tx, draft)?;
        let thread = repo::messages::get_row(tx, draft)?.and_then(|row| row.thread_id);
        if let Some(thread) = thread {
            repo::threads::recompute(tx, thread)?;
        }
        repo::search::index_message(tx, draft)?;
        repo::contacts::record_sent_recipients(tx, account, draft, now_ms())?;
        repo::actions::set_state(tx, id, "done", None)?;
        Ok((thread, staged))
    }).await.map_err(|error| {
        tracing::warn!(account, action_id=id, %error, "could not record accepted Outlook submission");
        CoreError::SendUncertain(UNCERTAIN.into())
    })?;
    ctx.bus.emit(CoreEvent::ActionState {
        action_id: id,
        state: "done".into(),
        error: None,
    });
    if let Some(thread) = thread {
        ctx.bus.emit(CoreEvent::MailUpdated {
            thread_ids: vec![thread],
        });
    }
    for path in staged {
        crate::remove_staged_attachment(&ctx.paths.draft_attachments_dir(), &path).await;
    }
    Ok(())
}

/// Room for the base64 encoding of a draft inside Graph's 4 MiB request.
const DRAFT_MIME: usize = 3 * 1024 * 1024;

/// The draft `draft` while it's one to keep in Outlook: a draft of the
/// account in Drafts with no send waiting, which goes out on its own. Gives
/// the id of its copy there.
fn draft_to_save(conn: &Connection, account: i64, draft: i64) -> Result<Option<Option<String>>> {
    Ok(conn
        .query_row(
            "SELECT m.graph_id FROM messages m JOIN folders f ON f.id = m.folder_id
             WHERE m.id = ?1 AND m.account_id = ?2 AND m.is_draft = 1 AND f.role = ?3
               AND NOT EXISTS (SELECT 1 FROM pending_actions a
                 WHERE a.message_id = m.id AND a.kind = 'send'
                   AND a.state IN ('pending', 'inflight'))",
            params![draft, account, roles::DRAFTS],
            |row| row.get(0),
        )
        .optional()?)
}

/// Deletes the message `id` from the Outlook Drafts folder, and nothing
/// that has left it, unless it's gone already.
async fn delete_remote_draft(api: &GraphMail<'_>, id: &str) -> Result<()> {
    let token = api.token().await?;
    let target = url(&["me", "mailFolders", "drafts", "messages", id])?;
    match checked(api.request(Method::DELETE, target, &token, None).await?).await {
        Ok(_) | Err(CoreError::NotFound(_)) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Saves a draft written here in the Outlook Drafts folder, in place of the
/// copy saved before, so Outlook and the user's other devices have it.
async fn save_draft(api: &GraphMail<'_>, action: &repo::actions::PendingAction) -> Result<()> {
    let ctx = api.ctx;
    let account = api.account.id;
    let Some(draft) = action.payload["draftId"].as_i64().or(action.message_id) else {
        return Ok(());
    };
    // Sent, thrown away or moved out of Drafts since: nothing to save.
    if ctx
        .db
        .read(move |conn| draft_to_save(conn, account, draft))
        .await?
        .is_none()
    {
        return Ok(());
    }
    let outgoing = crate::queue::build_outgoing(&ctx.db, &ctx.paths, account, draft).await?;
    if outgoing.raw.len() > DRAFT_MIME {
        tracing::warn!(
            account,
            draft,
            bytes = outgoing.raw.len(),
            "Outlook: the draft is larger than Graph takes in one request; it stays on this device"
        );
        return Ok(());
    }
    let token = api.token().await?;
    let response = checked(
        api.request(
            Method::POST,
            url(&["me", "messages"])?,
            &token,
            Some(("text/plain", STANDARD.encode(&outgoing.raw))),
        )
        .await?,
    )
    .await?;
    let created: Value = read_json(response).await?;
    let id = string(&created, "id")
        .filter(|id| !id.is_empty())
        .ok_or_else(|| CoreError::Network("Outlook draft is missing its ID".into()))?
        .to_owned();
    let saved = id.clone();
    let (kept, threads) = ctx
        .db
        .write(move |conn| {
            let tx = conn.transaction()?;
            let mut threads = Vec::new();
            let Some(previous) = draft_to_save(&tx, account, draft)? else {
                return Ok((false, threads));
            };
            // A sync that met the new copy first kept it as a message of its
            // own: it is this draft.
            let twin: Option<(i64, Option<i64>)> = tx
                .query_row(
                    "SELECT id, thread_id FROM messages
                     WHERE account_id = ?1 AND graph_id = ?2 AND id <> ?3",
                    params![account, saved, draft],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((twin, thread)) = twin {
                repo::messages::delete(&tx, twin)?;
                if let Some(thread) = thread {
                    repo::threads::recompute(&tx, thread)?;
                    threads.push(thread);
                }
            }
            tx.execute(
                "UPDATE messages SET graph_id = ?2, graph_removed = 0 WHERE id = ?1",
                params![draft, saved],
            )?;
            // The copy saved before goes; sync passes it over while that waits.
            if let Some(previous) = previous.filter(|previous| *previous != saved) {
                repo::actions::enqueue(
                    &tx,
                    account,
                    "delete_draft",
                    None,
                    None,
                    &json!({ "graphId": previous }),
                    None,
                )?;
            }
            tx.commit()?;
            Ok((true, threads))
        })
        .await?;
    if !threads.is_empty() {
        ctx.bus.emit(CoreEvent::MailUpdated { thread_ids: threads });
    }
    if !kept {
        // Sent or thrown away while it went up: the new copy goes again.
        delete_remote_draft(api, &id).await?;
    }
    Ok(())
}

async fn change_read_state(
    api: &GraphMail<'_>,
    action: &repo::actions::PendingAction,
) -> Result<()> {
    let account = api.account.id;
    let id = action.message_id;
    let read = action.kind == "mark_read";
    // A later swipe can overtake a change delayed by a network failure.
    // Only send the optimistic value still present in this account.
    let remote: Option<String> = api
        .ctx
        .db
        .read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT graph_id FROM messages
                     WHERE account_id = ?1 AND id = ?2 AND is_read = ?3 AND graph_id IS NOT NULL",
                    params![account, id, read],
                    |row| row.get(0),
                )
                .optional()?)
        })
        .await?;
    let Some(remote) = remote else {
        return Ok(());
    };
    if matches!(remote.as_str(), "" | "." | "..") {
        return Err(CoreError::Other("Invalid Outlook message ID".into()));
    }
    let target = url(&["me", "messages", &remote])?;
    // Like Graph mail, leave delivery of read receipts to the user's choice.
    let body = if read {
        json!({"isRead": true, "isReadReceiptRequested": false})
    } else {
        json!({"isRead": false})
    };
    let token = api.token().await?;
    let response = api
        .request(
            Method::PATCH,
            target,
            &token,
            Some(("application/json", body.to_string())),
        )
        .await?;
    checked(response).await?;
    Ok(())
}

async fn mail_change(api: &GraphMail<'_>, action: &repo::actions::PendingAction) -> Result<()> {
    match action.kind.as_str() {
        "mark_read" | "mark_unread" => change_read_state(api, action).await,
        "save_draft" => save_draft(api, action).await,
        "delete_draft" => match action.payload["graphId"].as_str() {
            Some(id) => delete_remote_draft(api, id).await,
            None => Ok(()),
        },
        _ => Err(unsupported(&action.kind)),
    }
}

/// Carries out the account's due draft and read-state changes.
async fn run_mail_changes(api: &GraphMail<'_>, inflight: &mut Option<i64>) -> Result<bool> {
    let ctx = api.ctx;
    let account = api.account.id;
    let actions = ctx
        .db
        .read(move |conn| repo::actions::due_outlook_changes(conn, account, now_ms(), 20))
        .await?;
    for action in actions {
        let id = action.id;
        *inflight = Some(id);
        if !ctx
            .db
            .write(move |conn| repo::actions::try_claim(conn, id))
            .await?
        {
            *inflight = None;
            continue;
        }
        match mail_change(api, &action).await {
            Ok(()) => {
                ctx.db
                    .write(move |conn| repo::actions::set_state(conn, id, "done", None))
                    .await?;
                ctx.bus.emit(CoreEvent::ActionState {
                    action_id: id,
                    state: "done".into(),
                    error: None,
                });
            }
            Err(error @ CoreError::RateLimited { .. }) => {
                crate::queue::defer_limited(ctx, &[id], &error).await?;
                *inflight = None;
                return Err(error);
            }
            Err(
                error @ (CoreError::NeedsReauth
                | CoreError::Auth(_)
                | CoreError::Offline
                | CoreError::Network(_)),
            ) => {
                let message = error.to_string();
                ctx.db
                    .write(move |conn| {
                        repo::actions::defer_offline(conn, id, now_ms() + 30_000, &message)
                    })
                    .await?;
                *inflight = None;
                return Err(error);
            }
            Err(error) => {
                tracing::warn!(account, action_id = id, kind = %action.kind, %error, "Outlook: a mail change failed");
                let message = error.to_string();
                ctx.db
                    .write(move |conn| {
                        repo::actions::set_state(conn, id, "failed", Some(&message))
                    })
                    .await?;
                ctx.bus.emit(CoreEvent::ActionState {
                    action_id: id,
                    state: "failed".into(),
                    error: Some(error.to_string()),
                });
            }
        }
        *inflight = None;
    }
    ctx.db
        .read(move |conn| {
            Ok(!repo::actions::due_outlook_changes(conn, account, now_ms(), 1)?.is_empty())
        })
        .await
}

async fn run_actions(api: &GraphMail<'_>, inflight: &mut Option<i64>) -> Result<bool> {
    let more_sends = run_send_actions(api, inflight).await?;
    let more_changes = run_mail_changes(api, inflight).await?;
    Ok(more_sends || more_changes)
}

async fn run_send_actions(api: &GraphMail<'_>, inflight: &mut Option<i64>) -> Result<bool> {
    let ctx = api.ctx;
    let account = api.account.id;
    let actions = ctx
        .db
        .read(move |conn| repo::actions::due_sends(conn, account, now_ms(), 20))
        .await?;
    for action in actions {
        let id = action.id;
        *inflight = Some(id);
        if ctx
            .db
            .write(move |conn| repo::actions::try_claim(conn, id))
            .await?
        {
            if let Err(error) = submit(api, &action).await {
                let message = error.to_string();
                let event_message = message.clone();
                let state = match &error {
                    CoreError::RateLimited { .. } => {
                        crate::queue::defer_limited(ctx, &[id], &error).await?;
                        *inflight = None;
                        return Err(error);
                    }
                    CoreError::NeedsReauth
                    | CoreError::Auth(_)
                    | CoreError::Offline
                    | CoreError::Network(_) => {
                        let retry = if matches!(error, CoreError::NeedsReauth | CoreError::Auth(_))
                        {
                            60_000
                        } else {
                            30_000
                        };
                        ctx.db
                            .write(move |conn| {
                                repo::actions::defer_offline(conn, id, now_ms() + retry, &message)
                            })
                            .await?;
                        "retrying"
                    }
                    CoreError::SendUncertain(_) => {
                        ctx.db
                            .write_durable(move |tx| {
                                repo::actions::fail_uncertain(tx, id, &message)
                            })
                            .await?;
                        "failed"
                    }
                    _ => {
                        ctx.db
                            .write(move |conn| {
                                repo::actions::set_state(conn, id, "failed", Some(&message))
                            })
                            .await?;
                        "failed"
                    }
                };
                ctx.bus.emit(CoreEvent::ActionState {
                    action_id: id,
                    state: state.into(),
                    error: Some(event_message),
                });
                if state == "retrying" {
                    *inflight = None;
                    return Err(error);
                }
            }
        }
        *inflight = None;
    }
    ctx.db
        .read(move |conn| repo::actions::has_due_sends(conn, account, now_ms()))
        .await
}

async fn abandon_action(ctx: &SyncCtx, inflight: Option<i64>) {
    let Some(id) = inflight else {
        return;
    };
    let result = ctx
        .db
        .write_durable(move |tx| {
            let Some(action) =
                repo::actions::get(tx, id)?.filter(|action| action.state == "inflight")
            else {
                return Ok(None);
            };
            if action.payload["smtpEndOfData"].as_bool() == Some(true) {
                repo::actions::fail_uncertain(tx, id, UNCERTAIN)?;
                Ok(Some(("failed", Some(UNCERTAIN.into()))))
            } else {
                repo::actions::set_state(tx, id, "pending", None)?;
                Ok(Some(("pending", None)))
            }
        })
        .await;
    match result {
        Ok(Some((state, error))) => ctx.bus.emit(CoreEvent::ActionState {
            action_id: id,
            state: state.into(),
            error,
        }),
        Ok(None) => {}
        Err(error) => tracing::warn!(action_id=id, %error, "could not release Outlook send claim"),
    }
}

type SyncWaiters = Vec<oneshot::Sender<std::result::Result<(), String>>>;

fn complete_sync(waiters: &mut SyncWaiters, result: std::result::Result<(), String>) {
    for waiter in waiters.drain(..) {
        let _ = waiter.send(result.clone());
    }
}

pub(super) fn spawn(
    ctx: SyncCtx,
    config: AccountConfig,
    commands: mpsc::Receiver<SyncCmd>,
    reads: mpsc::Receiver<PriorityFetchCmd>,
    settings: watch::Receiver<AccountSettings>,
) -> Vec<JoinHandle<()>> {
    vec![crate::net::timeouts::spawn(async move {
        let api = GraphMail {
            ctx: &ctx,
            account: &config,
        };
        let (body_tx, body_rx) = mpsc::channel(32);
        // The priority reader can progress while a page is downloading.
        // Both futures belong to this worker and stop when it shuts down.
        tokio::select! {
            _ = run_actor(&api, commands, settings, body_tx) => {}
            _ = run_reader(&api, reads, body_rx) => {}
        }
    })]
}

#[derive(Default)]
struct Wake {
    sync: bool,
    sends: bool,
    network_back: bool,
}

fn command(
    cmd: Option<SyncCmd>,
    wake: &mut Wake,
    waiters: &mut SyncWaiters,
    bodies: &mpsc::Sender<i64>,
) -> bool {
    match cmd {
        None | Some(SyncCmd::Shutdown) => return false,
        Some(SyncCmd::SyncNow { complete }) => {
            wake.sync = true;
            wake.sends = true;
            waiters.extend(complete);
        }
        Some(SyncCmd::RunActions) => wake.sends = true,
        Some(SyncCmd::NetworkBack) => wake.network_back = true,
        Some(SyncCmd::FetchBody { message_id }) => {
            let _ = bodies.try_send(message_id);
        }
    }
    true
}

async fn run_actor(
    api: &GraphMail<'_>,
    mut commands: mpsc::Receiver<SyncCmd>,
    mut settings: watch::Receiver<AccountSettings>,
    bodies: mpsc::Sender<i64>,
) {
    let ctx = api.ctx;
    let account = api.account.id;
    let live_since = ingest::live_since(now_ms());
    let mut waiters = SyncWaiters::new();
    let mut inflight = None;
    let mut wake = Wake {
        sync: true,
        sends: true,
        network_back: false,
    };
    let mut next = None;
    let mut discovery = None;
    let mut settings_open = true;
    let mut needs_reauth = false;
    let mut backoff = pacing::Backoff::default();
    if wait_for_turn(ctx, account, &mut commands, &mut waiters).await {
        'actor: loop {
            if ctx.pace.account(account).paused().is_some() {
                match wait_out_pause(ctx, account, &mut commands, &mut waiters).await {
                    PauseEnd::Shutdown => break,
                    PauseEnd::Asked | PauseEnd::Over => {
                        wake.sync = true;
                        wake.sends = true;
                    }
                }
            }
            while let Ok(cmd) = commands.try_recv() {
                if !command(Some(cmd), &mut wake, &mut waiters, &bodies) {
                    break 'actor;
                }
            }
            // A reconnect may arrive while a sign-in is still in flight.
            // Apply it only after that attempt and any server pause finish.
            if std::mem::take(&mut wake.network_back) && !needs_reauth {
                wake.sync = true;
                wake.sends = true;
            }
            if !wake.sync && !wake.sends {
                tokio::select! {
                    cmd = commands.recv() => {
                        if !command(cmd, &mut wake, &mut waiters, &bodies) { break; }
                    }
                    change = settings.changed(), if settings_open => {
                        settings_open = change.is_ok();
                        wake.sync = settings_open;
                    }
                    () = async {
                        match next {
                            Some(at) => tokio::time::sleep_until(at).await,
                            None => pending().await,
                        }
                    } => {
                        wake.sync = true;
                        wake.sends = true;
                    }
                }
                continue;
            }

            let work = std::mem::take(&mut wake);
            let mut completing = if work.sync {
                std::mem::take(&mut waiters)
            } else {
                Vec::new()
            };
            let result = {
                let cycle = async {
                    let more_sends = if work.sends {
                        run_actions(api, &mut inflight).await?
                    } else {
                        false
                    };
                    if !work.sync {
                        return Ok((more_sends, None));
                    }
                    set_state(ctx, account, "syncing").await;
                    let done = sync_mail(api, &mut discovery, live_since).await?;
                    Ok::<_, CoreError>((more_sends, Some(done)))
                };
                tokio::pin!(cycle);
                loop {
                    tokio::select! {
                        biased;
                        cmd = commands.recv() => {
                            if !command(cmd, &mut wake, &mut waiters, &bodies) { break None; }
                        }
                        change = settings.changed(), if settings_open => {
                            settings_open = change.is_ok();
                            wake.sync |= settings_open;
                        }
                        result = &mut cycle => break Some(result),
                    }
                }
            };
            let Some(result) = result else {
                waiters.append(&mut completing);
                break;
            };
            if inflight.is_some() {
                abandon_action(ctx, inflight.take()).await;
            }
            let settings_snapshot = settings.borrow_and_update().clone();
            match result {
                Ok((more_sends, done)) => {
                    if done.is_some() {
                        needs_reauth = false;
                    }
                    backoff.reset();
                    if ctx.pace.account(account).paused().is_none() {
                        ctx.pace.account(account).reached();
                        set_state(ctx, account, "idle").await;
                    }
                    ctx.bus.emit(CoreEvent::NetworkState { online: true });
                    complete_sync(&mut completing, Ok(()));
                    wake.sends |= more_sends;
                    if let Some(done) = done {
                        let delay = if done {
                            check_interval(&ctx.db, &settings_snapshot)
                                .await
                                .map(pacing::varied)
                        } else {
                            Some(BACKFILL_INTERVAL)
                        };
                        next = delay.map(|delay| Instant::now() + delay);
                    }
                }
                Err(error @ CoreError::RateLimited { .. }) => {
                    complete_sync(&mut completing, Err(error.to_string()));
                    wake.sync |= work.sync;
                    wake.sends |= work.sends;
                }
                Err(error @ (CoreError::NeedsReauth | CoreError::Auth(_))) => {
                    let message = error.to_string();
                    needs_reauth = true;
                    set_state_error(ctx, account, "needs_reauth", &message).await;
                    complete_sync(&mut completing, Err(message));
                    next = None;
                }
                Err(error) => {
                    let message = error.to_string();
                    set_state_error(ctx, account, "offline", &message).await;
                    ctx.bus.emit(CoreEvent::NetworkState { online: false });
                    complete_sync(&mut completing, Err(message));
                    next = Some(Instant::now() + backoff.after(&error).duration);
                }
            }
        }
    }
    commands.close();
    while let Ok(cmd) = commands.try_recv() {
        if let SyncCmd::SyncNow { complete } = cmd {
            waiters.extend(complete);
        }
    }
    complete_sync(&mut waiters, Err("Outlook Graph sync stopped".into()));
    abandon_action(ctx, inflight).await;
}

async fn sync_mail(
    api: &GraphMail<'_>,
    discovery: &mut Option<Instant>,
    live_since: i64,
) -> Result<bool> {
    let ctx = api.ctx;
    let account = api.account.id;
    let started = now_ms();
    let token = api.token().await?;
    if discovery.is_none_or(|next| Instant::now() >= next) {
        discover_folders(api, &token).await?;
        // The folder IDs and cursors live in SQLite between runs. During
        // backfill, avoid resolving the same aliases before every page.
        *discovery = Some(Instant::now() + Duration::from_secs(5 * 60));
    }
    let folders = ctx.db.read(move |conn| folders(conn, account)).await?;
    let mut finished = 0;
    let total = folders.len() as u64;
    for folder in folders {
        let inbox = folder.role.as_deref() == Some(roles::INBOX);
        match sync_folder(api, &token, folder, live_since).await {
            Ok(true) => {
                finished += 1;
                if inbox {
                    caught_up(ctx, account, started).await;
                }
            }
            Ok(false) => {}
            Err(error @ CoreError::NotFound(_)) if !inbox => {
                *discovery = None;
                tracing::debug!(account, %error, "Outlook folder may have been removed");
            }
            Err(error) => return Err(error),
        }
    }
    if finished == total {
        reconcile_removals(api).await?;
    }
    super::engine::settle_waiting_rules(ctx, account).await;
    ctx.bus.emit(CoreEvent::SyncProgress(SyncProgress {
        account_id: account,
        folder: "Outlook".into(),
        phase: if finished == total {
            "idle"
        } else {
            "backfill"
        }
        .into(),
        done: finished,
        total,
    }));
    emit_sync_status(ctx, account).await;
    Ok(finished == total)
}

async fn run_reader(
    api: &GraphMail<'_>,
    mut reads: mpsc::Receiver<PriorityFetchCmd>,
    mut bodies: mpsc::Receiver<i64>,
) {
    loop {
        let cmd = tokio::select! {
            Some(cmd) = reads.recv() => cmd,
            Some(id) = bodies.recv() => PriorityFetchCmd::Body(id),
            else => pending().await,
        };
        match cmd {
            PriorityFetchCmd::Body(id) => {
                if let Err(error) = fetch_body(api, id).await {
                    tracing::warn!(account_id=api.account.id, message_id=id, %error, "Outlook body fetch failed");
                }
            }
            PriorityFetchCmd::Attachment {
                attachment_id,
                complete,
            } => {
                let _ = complete.send(
                    fetch_attachment(api, attachment_id)
                        .await
                        .map_err(|error| error.to_string()),
                );
            }
            PriorityFetchCmd::Search {
                tree,
                cursor,
                limit,
                complete,
            } => {
                let _ = complete.send(
                    search(api, &tree, cursor, limit)
                        .await
                        .map_err(|error| error.to_string()),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests;
