-- A device's own history of its conversations: text messages and voice
-- turns, sent and received, live or caught up. Who and what are sealed
-- with this device's history key; when, how long and whether heard are
-- not, to list and prune them.
CREATE TABLE items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    room TEXT NOT NULL,
    -- The server's number for it, 0 if it was never stored there.
    seq INTEGER NOT NULL DEFAULT 0,
    -- When it was sent, by the sender's signed clock.
    at INTEGER NOT NULL,
    -- 0: text; 1: voice.
    kind INTEGER NOT NULL,
    own INTEGER NOT NULL,
    -- A message's id or a turn's, so a copy that comes twice is kept once.
    uid TEXT NOT NULL,
    who BLOB NOT NULL,
    body BLOB,
    millis INTEGER NOT NULL DEFAULT 0,
    heard INTEGER NOT NULL DEFAULT 1,
    -- For a stored turn not downloaded yet: its epoch and sealed note.
    epoch INTEGER NOT NULL DEFAULT 0,
    size INTEGER NOT NULL DEFAULT 0,
    UNIQUE (room, uid)
);

CREATE INDEX items_room ON items (room, kind, id);
CREATE INDEX items_seq ON items (room, seq);

-- How far this device has caught up with each room's stored history.
CREATE TABLE cursors (
    room TEXT PRIMARY KEY,
    text_seq INTEGER NOT NULL DEFAULT 0,
    voice_seq INTEGER NOT NULL DEFAULT 0
);
