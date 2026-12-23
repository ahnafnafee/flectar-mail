-- Outlook / Microsoft Graph categories ("cats") for mail.
-- Definitions are per account, synced from GET /me/cats.
-- Messages carry their category names in graph_categories_json
-- (Graph returns `categories` as display names, `catIds` as ids).
CREATE TABLE IF NOT EXISTS graph_categories (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    graph_id TEXT NOT NULL,
    display_name TEXT NOT NULL,
    color TEXT NOT NULL DEFAULT 'Preset0',
    synced_at INTEGER NOT NULL,
    UNIQUE(account_id, graph_id)
);
CREATE INDEX IF NOT EXISTS idx_graph_categories_account
    ON graph_categories(account_id);

CREATE TABLE IF NOT EXISTS message_graph_categories (
    message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    category_id INTEGER NOT NULL REFERENCES graph_categories(id) ON DELETE CASCADE,
    PRIMARY KEY (message_id, category_id)
);
CREATE INDEX IF NOT EXISTS idx_message_graph_categories_category
    ON message_graph_categories(category_id, message_id);

ALTER TABLE messages ADD COLUMN graph_categories_json TEXT NOT NULL DEFAULT '[]';
