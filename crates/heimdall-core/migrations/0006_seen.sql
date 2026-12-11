-- Small things this device remembers having shown, by name: the hash of
-- the server's message of the day last said, so it is not said again at
-- every login.
CREATE TABLE seen (
    name TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
