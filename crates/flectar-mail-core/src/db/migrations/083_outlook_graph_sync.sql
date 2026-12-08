ALTER TABLE folders ADD COLUMN graph_id TEXT;
ALTER TABLE folders ADD COLUMN graph_cursor TEXT;
CREATE UNIQUE INDEX idx_folders_graph_id ON folders(account_id, graph_id)
    WHERE graph_id IS NOT NULL;

ALTER TABLE messages ADD COLUMN graph_id TEXT;
ALTER TABLE messages ADD COLUMN graph_removed INTEGER NOT NULL DEFAULT 0;
CREATE UNIQUE INDEX idx_messages_graph_id ON messages(account_id, graph_id)
    WHERE graph_id IS NOT NULL;
CREATE INDEX idx_messages_graph_removed ON messages(account_id, id)
    WHERE graph_removed = 1;
