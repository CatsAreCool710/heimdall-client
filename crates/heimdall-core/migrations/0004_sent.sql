-- Messages this device sent that the server has not numbered yet, by the
-- hash of their sealed bytes. A device cannot open its own message when it
-- comes back (MLS opens a message once, and never its sender's own), so
-- this is how it knows which of its items the server's number is for.
CREATE TABLE sent (
    room TEXT NOT NULL,
    hash BLOB NOT NULL,
    uid TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (room, hash)
);
