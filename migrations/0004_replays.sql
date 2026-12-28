-- 0004_replays.sql: optional replay payloads (T6.1, PLAN 2.5, STO-3, STO-7).
-- Rows are inserted only when SMG_RECORD_REPLAYS is enabled. Players inside the
-- log are seat numbers, never player ids, so account deletion needs no rewrite.
CREATE TABLE replay_logs (
  match_id      uuid NOT NULL,
  round_index   smallint NOT NULL,
  game_id       text NOT NULL,
  game_seed     bigint NOT NULL,
  time_limit_ms bigint NOT NULL,
  format        smallint NOT NULL CHECK (format = 1),
  log           bytea NOT NULL,
  PRIMARY KEY (match_id, round_index),
  FOREIGN KEY (match_id, round_index) REFERENCES rounds ON DELETE CASCADE
);
