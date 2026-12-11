-- Reactions to an item: who reacted with what, sealed like the item's
-- sender and body (with this device's key, bound to the item), so the
-- file alone does not say who reacted to what.
ALTER TABLE items ADD COLUMN reactions BLOB;
