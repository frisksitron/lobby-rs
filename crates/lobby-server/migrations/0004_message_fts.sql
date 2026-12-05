-- External-content FTS5 index over active Messages, kept in sync by triggers.
CREATE VIRTUAL TABLE messages_fts USING fts5(
    content,
    content='messages',
    content_rowid='seq',
    tokenize='unicode61'
);

INSERT INTO messages_fts(rowid, content)
SELECT seq, content FROM messages
WHERE deleted_at IS NULL AND content != '';

CREATE TRIGGER messages_fts_ai AFTER INSERT ON messages
WHEN new.deleted_at IS NULL AND new.content != ''
BEGIN
    INSERT INTO messages_fts(rowid, content) VALUES (new.seq, new.content);
END;

CREATE TRIGGER messages_fts_au AFTER UPDATE OF content, deleted_at ON messages
BEGIN
    INSERT INTO messages_fts(messages_fts, rowid, content)
    SELECT 'delete', old.seq, old.content
    WHERE old.deleted_at IS NULL AND old.content != '';
    INSERT INTO messages_fts(rowid, content)
    SELECT new.seq, new.content
    WHERE new.deleted_at IS NULL AND new.content != '';
END;

CREATE TRIGGER messages_fts_ad AFTER DELETE ON messages
WHEN old.deleted_at IS NULL AND old.content != ''
BEGIN
    INSERT INTO messages_fts(messages_fts, rowid, content)
    VALUES ('delete', old.seq, old.content);
END;
