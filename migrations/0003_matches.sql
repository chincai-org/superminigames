-- 0003_matches.sql: completed match reports (T6.1, PLAN 2.3, STO-2).
-- Live round state is intentionally not represented here (STO-4).
CREATE TABLE matches (
  id                      uuid PRIMARY KEY,
  lobby_id                uuid NOT NULL,
  seed                    bigint NOT NULL,
  rounds                  smallint NOT NULL CHECK (rounds BETWEEN 1 AND 100),
  round_time_limit_secs   integer NOT NULL CHECK (round_time_limit_secs BETWEEN 1 AND 3600),
  max_absent_round_starts smallint NOT NULL CHECK (max_absent_round_starts BETWEEN 1 AND 10),
  filter_mode             text NOT NULL CHECK (filter_mode IN ('allow', 'ban')),
  filter_game_ids         text[] NOT NULL,
  started_at              timestamptz NOT NULL,
  ended_at                timestamptz NOT NULL,
  ended_early             boolean NOT NULL
);
CREATE INDEX matches_ended_idx ON matches (ended_at DESC);

CREATE TABLE match_players (
  match_id     uuid NOT NULL REFERENCES matches(id) ON DELETE CASCADE,
  seat         smallint NOT NULL CHECK (seat BETWEEN 0 AND 3),
  player_id    uuid,
  final_rank   smallint NOT NULL,
  total_points integer NOT NULL,
  removed      boolean NOT NULL,
  PRIMARY KEY (match_id, seat)
);
CREATE INDEX match_players_player_idx ON match_players (player_id, match_id);

CREATE TABLE rounds (
  match_id    uuid NOT NULL REFERENCES matches(id) ON DELETE CASCADE,
  round_index smallint NOT NULL CHECK (round_index BETWEEN 0 AND 99),
  game_id     text,
  status      text NOT NULL CHECK (status IN ('scored', 'forfeit', 'skipped')),
  skip_reason text CHECK (skip_reason IN ('not_enough_players', 'empty_pool',
              'start_failed', 'no_results', 'invalid_report', 'game_aborted')),
  attempts    smallint NOT NULL,
  PRIMARY KEY (match_id, round_index)
);

-- One row per seat in every recorded round, including skipped rounds (PLAN 2.3).
CREATE TABLE round_results (
  match_id            uuid NOT NULL,
  round_index         smallint NOT NULL,
  seat                smallint NOT NULL,
  participated        boolean NOT NULL,
  place               smallint,
  points              smallint NOT NULL DEFAULT 0 CHECK (points BETWEEN 0 AND 12),
  disqualification    text CHECK (disqualification IN ('timer_expired', 'left_round')),
  forfeited           boolean NOT NULL DEFAULT false,
  removed_this_round  boolean NOT NULL DEFAULT false,
  PRIMARY KEY (match_id, round_index, seat),
  FOREIGN KEY (match_id, round_index) REFERENCES rounds ON DELETE CASCADE,
  FOREIGN KEY (match_id, seat) REFERENCES match_players ON DELETE CASCADE
);
