# Contact / email autocomplete per mailbox — investigation

Date: 2026-12-22. Branch: `upstream-merge2` (86da2ef9).
Scope: how recipient autocomplete works today, what
"per mailbox" means in the code, and what a correct
per-account (per-mailbox) design would need.

## TL;DR

Autocomplete **already exists and is already account-scoped**
by default. It is not per-folder/mailbox, and the scoping is
leaky:

- The composer passes the **selected From account id** to
  `Core::list_contacts(prefix, Some(account_id), 6)`.
- Core calls `repo::contacts::autocomplete()` →
  `suggest()`, which unions:
  1. **saved** `contact_entries` (CardDAV / JMAP / local),
  2. **learned** `contacts` harvested from mail headers.
- `contact_suggest_all_accounts` (default **off**) turns
  `Some(account_id)` into `None` in Core, i.e. global.
- Saved **local** contacts are visible in **every** account
  (`directory_accounts` CROSS JOINs all accounts), CardDAV /
  JMAP contacts only in their own account, learned contacts
  only in accounts whose mail mentioned them.
- There is **no folder / mailbox (Inbox, Sent, …) dimension**
  anywhere: `harvest()` only records `account_id`, never
  `folder_id`. "Per mailbox" in the code means per **account**.
- Ranking is `send_count*3 + recv_count` (per-account when
  scoped, global otherwise), then email. No recency, no
  "sent vs received" preference, no sender-identity scoping.

If you want true per-mailbox behaviour, the work is in the
data model (a `contact_mailboxes` / folder dimension), not
the UI — the UI already re-queries on every keystroke and on
every From-account change.

## End-to-end flow today

### 1. UI trigger — `ui/components/email-composer.slint`

- `ComposerRecipients` (`ui/components/composer-fields.slint:673`)
  has three `RecipientRow`s (To / Cc / Bcc), each firing
  `edited(value) → search-field(field, value)` on every edit.
- `search-field` sets `active-recipient` (0=To, 1=Cc, 2=Bcc),
  un-dismisses, and calls `search-contacts(value)` (the
  **last entry** only, via `compose_recipient_query`).
- The parent `EmailComposer` forwards it as
  `root.search-contacts(value, root.selected-account-id, true)`
  (typed=true). Changing the **From account** re-fires it with
  `typed=false` on the current field's value.
- Rust `ComposeSession::search_contacts()` (`src/composer/suggestions.rs:39`):
  - clears the menu (ticket / generation counter),
  - extracts the last comma/semicolon/newline entry as `query`,
  - snapshots already-typed addresses from To+Cc+Bcc to
    exclude them,
  - `account_id = (account > 0).then_some(account as i64)`,
  - spawns `Core::list_contacts(query, account_id, 6)`,
  - renders `ComposeContact` rows (`name`, `email`, `initials`,
    `avatar_tone`, `directory: index >= local_count`).
- Click / Enter → `complete_compose_recipient()` replaces
  only the last entry with `Name <email>, `, de-duplicating
  against already-committed entries.

### 2. Core API — `crates/flectar-mail-core/src/lib.rs:11153`

```rust
pub async fn list_contacts(&self, prefix: String,
                           account_id: Option<i64>, limit: i64)
    -> Result<Vec<Address>>
```

- If `settings.contact_suggest_all_accounts` is on, force
  `account_id = None` (global).
- Else pass through. `limit` clamped to 1..=50; the composer
  asks for 6.
- `include_suggestions = settings.suggest_learned_contacts`
  (default on). Saved contacts are always included.

### 3. SQL — `crates/flectar-mail-core/src/db/repo/contacts.rs:345`

`autocomplete()` is a thin wrapper over `suggest()`:

```sql
WITH candidates AS (
    SELECT ... FROM contact_entries e JOIN contact_values v
      WHERE v.kind='EMAIL'                       -- saved
    UNION ALL
    SELECT -id, name, email, folded, 0
      FROM contacts WHERE ?include_suggestions=1 -- learned
), matches AS (
    ... WHERE folded LIKE %token% ... AND email LIKE @ ...
    AND (?account IS NULL OR EXISTS (
            SELECT 1 FROM directory_accounts
            WHERE contact_id = c.id AND account_id = ?account))
)
SELECT name, email, affinity
ORDER BY affinity DESC, email
LIMIT ?
```

Affinity (line 318):

```sql
COALESCE(
  (SELECT ca.send_count*3 + ca.recv_count
     FROM contact_accounts ca JOIN contacts h
     WHERE h.email = c.email AND ca.account_id = ?account),
  (SELECT h.send_count*3 + h.recv_count FROM contacts h
     WHERE h.email = c.email), 0)
```

Note: affinity joins by **email**, not by candidate id, so a
saved entry inherits the learned row's affinity. When
`account_id` is NULL, affinity is global.

`directory_accounts` (latest, migration 111) is a view:

```sql
CardDAV objects   → their address book's account
JMAP cards        → their JMAP account
contact_entries   → CROSS JOIN all non-local accounts  -- leak
contact_accounts  → learned, per account (id stored as -id)
```

### 4. Learning — where per-account data comes from

- `harvest(conn, account_id, addr, sent, when)` (contacts.rs:87):
  upserts the global `contacts` row (by lowercase email) and
  the per-account `contact_accounts` row. Called from IMAP
  ingest, Gmail, JMAP, Graph and autolabel sync.
- `record_sent_recipients()` on successful send, gated by
  `collect_outgoing_contacts`, de-duplicated by
  `contact_learning_recorded`.
- **No folder_id is ever stored.** A contact learned from
  Inbox, Sent, Spam or a subfolder is indistinguishable.
- Settings (all global, `models.rs:4561`):
  - `contact_suggest_all_accounts` (default off)
  - `collect_outgoing_contacts` (default on)
  - `collect_incoming_contacts` (default off)
  - `suggest_learned_contacts` (default on)

## What "per mailbox" should mean

Three candidate meanings, in increasing scope:

| Meaning | Key | Status today |
|---|---|---|
| Per **account** (From) | `accounts.id` | Done, leaky (local saved contacts global) |
| Per **sender identity** | `sender_identities` (From address) | Not done — `account_id` only |
| Per **folder / mailbox** (Inbox, Sent, Projects/…) | `folders.id` | Not done — no column |

For a compose-time autocomplete, per-account (optionally per
sender identity) is the useful one: "when writing **from**
work@…, suggest people I've emailed **from work@…**". Per
folder only matters for the Contacts workspace / search
suggestions, not for To/Cc/Bcc.

## Gaps / bugs found

1. **Local saved contacts leak across accounts** —
   `directory_accounts` CROSS JOINs `contact_entries` to every
   non-local account, so a manually saved contact appears
   when composing from any account, even with
   `contact_suggest_all_accounts = off`.
2. **Affinity is email-joined, not identity-joined** — a
   saved CardDAV entry and a learned row for the same email
   share one affinity, computed from whichever `contacts`
   row matches first. Two different people with the same
   email (case variants) collapse in the `ROW_NUMBER()`
   dedup.
3. **No recency** — `last_interacted` is harvested but never
   used in `suggest()` ordering. A contact emailed 100 times
   in 2020 beats one emailed twice yesterday.
4. **No sender-identity scoping** — changing From within an
   account (e.g. `me@work` vs `me@personal` on one IMAP
   account) re-uses the same `account_id`.
5. **Race / stale results** — `search_contacts` clears the
   menu on every keystroke and relies on a ticket counter;
   the local (DB) and remote (company directory) phases
   share one ticket, so a slow local query can overwrite a
   newer one if `contact_lookup.current(ticket)` is checked
   before the `ui.get_account_id()` check. No debounce on
   the local path.
6. **Empty-query behaviour** — `search_contacts` returns
   early on an empty last entry, so a fresh composer shows
   nothing until the user types ≥1 char (unlike the
   From-change path, which re-queries with the current
   field value, possibly empty → also nothing).
7. **Performance** — every keystroke does a full
   `folded LIKE '%tok%'` scan over `contact_entries` ∪
   `contacts` with a correlated affinity subquery per row.
   Fine at ~1k contacts, slow at ~10k+.

## How to do it properly (design)

### Data model

- Keep `contacts` (global learned) and `contact_entries`
  (saved) as-is.
- Add `contact_account_affinity(contact_id, account_id,
  send_count, recv_count, last_interacted)` — i.e. promote
  `contact_accounts` to be the single source of truth, keyed
  by **candidate id** (positive = saved entry, negative =
  learned), not by email.
- Add `contact_sender_affinity` if From-identity scoping is
  wanted (join `sender_identities.id`).
- For per-folder learning (optional, Contacts workspace
  only): add `contact_folder_hits(contact_id, folder_id,
  count, last_seen)`. Do **not** put folder in the compose
  path — it adds noise to To/Cc/Bcc.
- Local saved contacts: give `contact_entries` an
  `owner_account_id` (NULL = all accounts, set on save from
  the current account). Replace the CROSS JOIN with
  `owner_account_id IS NULL OR owner_account_id = ?account`.

### Query

One `suggest()` function, parameterised by
`scope: AccountScope { All, Account(i64), SenderIdentity(i64) }`:

```sql
SELECT name, email, affinity
FROM candidates
WHERE folded LIKE %token%
  AND (scope = All OR candidate.scope_id = ?scope)
ORDER BY affinity DESC, last_interacted DESC, email
LIMIT 6
```

- Affinity: `send*3 + recv` for the scope, plus a recency
  boost (e.g. `* (1 + last_interacted / 30d)` capped).
- Dedup by email (case-insensitive), preferring saved over
  learned, then highest affinity.

### Composer

- Keep the existing ticket / generation pattern, add a
  150 ms debounce on the local path (the remote path already
  debounces via `company_directory::DEBOUNCE`).
- Pass the **selected From identity id** (not just account)
  from `AccountMailPreferences.composer-sender-index` →
  `search_contacts(recipients, account_id, sender_id, typed)`.
- Cache per `(account_id, sender_id)` in the session so
  From-account switches don't re-query on every keystroke.

### Settings

- Replace the 4 global booleans with one
  `contact_discovery` struct: `{ learn_outgoing, learn_incoming,
  suggest_learned, scope: All | PerAccount | PerSender }`.
- Default: `PerAccount`, learned on, saved always.

### Tests

- Core: `autocomplete_scopes_to_account` (exists) +
  local-saved-contact leak test, sender-identity test,
  affinity-vs-recency ordering test.
- UI: `tests/composer_suggestions.rs` — From change
  re-queries with the new account id; empty query shows
  nothing; last-entry-only completion.

## Recommended next step

Fix the `directory_accounts` CROSS JOIN leak first (one
migration + one query change, ~30 lines), then add the
sender-identity scope. Per-folder learning is a separate
Contacts-workspace feature and should not block compose
autocomplete.
