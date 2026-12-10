-- Items deleted for everyone, or here, by their id: a copy the server
-- sends again is not kept again. Kept as long as the keys that could open
-- such a copy may be.
CREATE TABLE removed (
    room TEXT NOT NULL,
    uid TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (room, uid)
);
