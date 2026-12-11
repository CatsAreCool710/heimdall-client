-- What a turn's audio is encoded with: "opus", or "codec2" for very low
-- quality. Every turn before this was Opus.
ALTER TABLE items ADD COLUMN codec TEXT NOT NULL DEFAULT 'opus';
