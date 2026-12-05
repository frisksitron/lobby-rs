ALTER TABLE messages ADD COLUMN reply_to INTEGER REFERENCES messages(seq);
CREATE INDEX messages_reply_to ON messages(reply_to) WHERE reply_to IS NOT NULL;

CREATE TABLE message_reactions (
  message_seq INTEGER NOT NULL REFERENCES messages(seq),
  user_id     TEXT    NOT NULL REFERENCES users(id),
  emoji       TEXT    NOT NULL,
  created_at  INTEGER NOT NULL,
  PRIMARY KEY (message_seq, user_id, emoji)
) STRICT;
CREATE INDEX message_reactions_msg ON message_reactions(message_seq, created_at);
