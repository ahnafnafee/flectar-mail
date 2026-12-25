use super::*;
use crate::db::Db;
use std::sync::Arc;

#[tokio::test]
async fn delta_cursor_round_trips_by_folder() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("mail.db");
    let db = Db::open(&path).unwrap();
    let link =
        "https://graph.microsoft.com/v1.0/me/mailFolders/inbox/messages/delta?$deltatoken=a%2Bb%3D";
    let (inbox, sent) = db
        .write(move |conn| {
            let config = crate::db::testutil::outlook_graph_account(conn);
            let inbox = repo::folders::upsert(conn, config.id, "INBOX", None, Some(roles::INBOX))?;
            let sent =
                repo::folders::upsert(conn, config.id, "Sent Items", None, Some(roles::SENT))?;
            let cursor = Cursor::Changes {
                link: link.into(),
                more: false,
            };
            save_cursor(conn, inbox, &cursor)?;
            Ok((inbox, sent))
        })
        .await
        .unwrap();
    drop(db);
    let reopened = Db::open(&path).unwrap();
    reopened
        .read(move |conn| {
            assert_eq!(
                load_cursor(conn, inbox)?,
                Cursor::Changes {
                    link: link.into(),
                    more: false
                }
            );
            assert_eq!(load_cursor(conn, sent)?, Cursor::Start);
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn partial_updates_preserve_categories_until_explicitly_cleared() {
    use crate::graph::categories::message_categories;

    let directory = tempfile::tempdir().unwrap();
    let db = Db::open(&directory.path().join("mail.db")).unwrap();
    db.write(|conn| {
        let account = crate::db::testutil::outlook_graph_account(conn).id;
        let inbox = Folder {
            id: repo::folders::upsert(conn, account, "INBOX", None, Some(roles::INBOX))?,
            remote: "inbox-id".into(),
            role: Some(roles::INBOX.into()),
        };
        let initial = json!({
            "id": "m1", "subject": "An email", "categories": ["Project, X", "Café"]
        });
        let id = store_page(conn, account, &inbox, vec![initial], None)?.ids[0];
        let change = json!({"id": "m1", "isRead": true});
        store_page(conn, account, &inbox, vec![change], None)?;
        assert_eq!(message_categories(conn, id)?, ["Project, X", "Café"]);
        let cleared = json!({"id": "m1", "categories": []});
        store_page(conn, account, &inbox, vec![cleared], None)?;
        assert!(message_categories(conn, id)?.is_empty());
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn late_tombstone_does_not_remove_mail_that_moved_to_another_folder() {
    let directory = tempfile::tempdir().unwrap();
    let db = Db::open(&directory.path().join("mail.db")).unwrap();
    db.write(|conn| {
        let account = crate::db::testutil::outlook_graph_account(conn).id;
        let inbox = Folder {
            id: repo::folders::upsert(conn, account, "INBOX", None, Some(roles::INBOX))?,
            remote: "inbox-id".into(),
            role: Some(roles::INBOX.into()),
        };
        let archive = Folder {
            id: repo::folders::upsert(conn, account, "Archive", None, Some(roles::ARCHIVE))?,
            remote: "archive-id".into(),
            role: Some(roles::ARCHIVE.into()),
        };
        let id = store_page(
            conn,
            account,
            &inbox,
            vec![json!({
                "id": "immutable-1", "parentFolderId": inbox.remote, "subject": "An email",
            })],
            None,
        )?
        .ids[0];
        repo::messages::store_body(
            conn,
            id,
            Some("Cached body"),
            None,
            None,
            false,
            Some("Cached body"),
        )?;
        store_page(
            conn,
            account,
            &archive,
            vec![json!({
                "id": "immutable-1", "parentFolderId": archive.remote, "bodyPreview": "Preview",
            })],
            None,
        )?;
        store_page(
            conn,
            account,
            &inbox,
            vec![json!({
                "id": "immutable-1", "@removed": { "reason": "deleted" },
            })],
            None,
        )?;
        let (folder, removed, snippet): (i64, bool, String) = conn.query_row(
            "SELECT folder_id, graph_removed, snippet FROM messages WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        assert_eq!(
            (folder, removed, snippet),
            (archive.id, false, "Cached body".into())
        );
        Ok(())
    })
    .await
    .unwrap();
}

#[test]
fn well_known_folders_map_to_local_roles() {
    assert_eq!(
        WELL_KNOWN.map(|(alias, role, _)| (alias, role)),
        [
            ("inbox", "inbox"),
            ("drafts", "drafts"),
            ("sentitems", "sent"),
            ("deleteditems", "trash"),
            ("junkemail", "spam"),
            ("archive", "archive"),
        ]
    );
}

#[test]
fn retry_after_is_a_minimum_and_exponential_backoff_is_capped() {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(reqwest::header::RETRY_AFTER, "5".parse().unwrap());
    let error = crate::graph::throttled(429, crate::net::retry_after::of(&headers), "").unwrap();
    let mut backoff = pacing::Backoff::default();
    let delays = (0..12)
        .map(|_| backoff.after_with(&error, 0.0).duration.as_secs())
        .collect::<Vec<_>>();
    assert_eq!(delays, [5, 5, 5, 8, 16, 32, 64, 128, 256, 300, 300, 300]);
    let error = crate::graph::throttled(429, None, "").unwrap();
    let mut backoff = pacing::Backoff::default();
    assert_eq!(
        backoff.after_with(&error, 0.5).duration,
        Duration::from_secs(60)
    );
    assert_eq!(
        backoff.after_with(&error, 0.5).duration,
        Duration::from_secs(120)
    );
    for _ in 0..12 {
        backoff.after_with(&error, 0.5);
    }
    assert_eq!(
        backoff.after_with(&error, 0.5).duration,
        Duration::from_secs(3600)
    );
}

#[test]
fn messages_url_keeps_projection_and_opaque_paging_token() {
    let target = messages_url("inbox", false, Some("a+/b=")).unwrap();
    assert_eq!(target.path(), "/v1.0/me/mailFolders/inbox/messages");
    let pairs: HashMap<_, _> = target.query_pairs().collect();
    assert_eq!(pairs["$select"], MESSAGE_FIELDS);
    assert_eq!(pairs["$top"], "75");
    assert_eq!(pairs["$skiptoken"], "a+/b=");
    assert!(
        messages_url("folder/a", true, None)
            .unwrap()
            .path()
            .ends_with("/folder%2Fa/messages/delta")
    );
}

#[test]
fn list_delta_and_search_request_supported_message_properties() {
    for url in [
        messages_url("inbox", false, None).unwrap(),
        messages_url("inbox", true, None).unwrap(),
        messages_url("sentitems", false, None).unwrap(),
        messages_url("sentitems", true, None).unwrap(),
        search_url("invoice", 20, None).unwrap(),
    ] {
        let pairs: HashMap<_, _> = url.query_pairs().collect();
        let fields: Vec<_> = pairs["$select"].split(',').collect();
        assert!(fields.contains(&"categories"));
        assert!(!fields.contains(&"catIds"));
        assert_eq!(
            fields.contains(&"internetMessageHeaders"),
            url.path().contains("/sentitems/")
        );
    }
}

#[test]
fn obsolete_message_links_restart_without_rewriting_opaque_tokens() {
    let link = "https://graph.microsoft.com/v1.0/me/messages?%24select=id%2Ccategories%2CcatIds";
    for cursor in [
        Cursor::List(link.into()),
        Cursor::Baseline(Some(link.into())),
        Cursor::Changes {
            link: link.into(),
            more: false,
        },
    ] {
        assert_eq!(
            folder_request("inbox", cursor).unwrap(),
            (Cursor::Start, messages_url("inbox", false, None).unwrap())
        );
    }
    assert_eq!(
        search_url("invoice", 20, Some(link)).unwrap(),
        search_url("invoice", 20, None).unwrap()
    );
    let valid = "https://graph.microsoft.com/v1.0/me/messages/delta?$deltatoken=catIds%2Ba%3D";
    assert_eq!(message_link(valid).unwrap().unwrap().as_str(), valid);
    assert!(message_link("https://other.invalid/v1.0/me/messages?$select=catIds").is_err());
}

#[test]
fn send_json_preserves_recipients_and_uses_graph_attachment_types() {
    let raw = concat!(
        "From: Sender <sender@example.test>\r\n",
        "To: reader@example.test\r\nCc: copy@example.test\r\n",
        "Subject: Two attachments\r\nMIME-Version: 1.0\r\n",
        "Content-Type: multipart/mixed; boundary=parts\r\n\r\n",
        "--parts\r\nContent-Type: text/plain\r\n\r\nMessage body\r\n",
        "--parts\r\nContent-Type: text/plain\r\n",
        "Content-Disposition: attachment; filename=note.txt\r\n\r\n",
        "Note\r\n",
        "--parts\r\nContent-Type: message/rfc822\r\n",
        "Content-Disposition: attachment; filename=forwarded.eml\r\n\r\n",
        "From: original@example.test\r\nSubject: Original\r\n\r\nOriginal body\r\n",
        "--parts--\r\n",
    );
    let payload = send_json(raw.as_bytes(), "submission@example.test")
        .unwrap()
        .unwrap();
    assert_eq!(payload["saveToSentItems"], true);
    let message = &payload["message"];
    assert_eq!(
        message["toRecipients"][0]["emailAddress"]["address"],
        "reader@example.test"
    );
    assert_eq!(
        message["ccRecipients"][0]["emailAddress"]["address"],
        "copy@example.test"
    );
    let parts = &message["attachments"];
    assert_eq!(parts[0]["@odata.type"], "#microsoft.graph.fileAttachment");
    assert_eq!(parts[0]["contentBytes"], "Tm90ZQ==");
    assert_eq!(parts[1]["@odata.type"], "#microsoft.graph.itemAttachment");
    assert_eq!(parts[1]["item"]["subject"], "Original");
}

fn sync_context(directory: &tempfile::TempDir) -> SyncCtx {
    let paths = Arc::new(crate::config::Paths::for_tests(directory.path()));
    let credentials: crate::accounts::credentials::CredentialStoreHandle = Arc::new(
        crate::accounts::credentials::DevelopmentFileCredentialStore::new(
            directory.path().join("credentials.json"),
        ),
    );
    SyncCtx::for_tests(
        Db::open(&directory.path().join("mail.db")).unwrap(),
        Db::deferred_calendar(directory.path().join("calendar.db")),
        paths,
        credentials,
    )
}

#[tokio::test]
async fn category_refresh_uses_the_outlook_master_list() {
    use crate::graph::test_server::{MockGraph, Response, grant};

    let directory = tempfile::tempdir().unwrap();
    let ctx = sync_context(&directory);
    let config = ctx
        .db
        .write(|conn| Ok(crate::db::testutil::outlook_graph_account(conn)))
        .await
        .unwrap();
    let mut mock = MockGraph::start(vec![Response::json(json!({
        "value": [{"id": "c1", "displayName": "Project", "color": "preset1"}]
    }))])
    .await;
    let refresh = format!("refresh-{}", mock.token);
    grant(&refresh, MS_GRAPH_DEFAULT_SCOPE, Some(&mock.token));
    ctx.tokens
        .store_initial(
            config.id,
            "mail-token".into(),
            Some(3600),
            Some(refresh),
            "oauth-client".into(),
            None,
        )
        .await
        .unwrap();
    let categories =
        crate::graph::categories::sync_categories(&ctx.db, &ctx.tokens, config.id, config.provider)
            .await
            .unwrap();
    let requests = mock.finish().await;
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/v1.0/me/outlook/masterCategories");
    assert_eq!(categories[0].display_name, "Project");
    assert_eq!(categories[0].color, "preset1");
}

#[tokio::test]
async fn shutdown_joins_worker_and_completes_sync_waiter() {
    let directory = tempfile::tempdir().unwrap();
    let ctx = sync_context(&directory);
    let config = ctx
        .db
        .write(|conn| Ok(crate::db::testutil::outlook_graph_account(conn)))
        .await
        .unwrap();
    let (tx, rx) = mpsc::channel(4);
    let (_read_tx, read_rx) = mpsc::channel(4);
    let (_settings_tx, settings_rx) = watch::channel(config.settings.clone());
    let (complete, done) = oneshot::channel();
    tx.send(SyncCmd::SyncNow {
        complete: Some(complete),
    })
    .await
    .unwrap();
    tx.send(SyncCmd::Shutdown).await.unwrap();
    let tasks = spawn(ctx, config, rx, read_rx, settings_rx);
    assert_eq!(tasks.len(), 1);
    for task in tasks {
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
    }
    assert_eq!(
        done.await.unwrap().unwrap_err(),
        "Outlook Graph sync stopped"
    );
}
