-- Channels' welcome messages as read here, sealed like the items: to show
-- them again, and to seal them again for those who join later.
CREATE TABLE welcomes (
    room TEXT PRIMARY KEY,
    note BLOB NOT NULL
);
