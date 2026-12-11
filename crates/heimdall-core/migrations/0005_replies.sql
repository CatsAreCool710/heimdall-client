-- A reply names the message it answers by that message's id, which came
-- inside the sealed message. Kept like the item's own id: in this file,
-- which is encrypted as a whole.
ALTER TABLE items ADD COLUMN reply TEXT;
CREATE INDEX items_reply ON items (room, reply) WHERE reply IS NOT NULL;
