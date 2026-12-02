-- 0001_accounts.sql: accounts and sessions (T3.3, PLAN 2.3, SEC-2, SEC-6).
--
-- `citext` makes the username and email uniqueness checks case-insensitive
-- without a functional index, so `Alice` and `alice` are the same account
-- (SEC-19: "Email is stored lowercased and unique", usernames likewise).
CREATE EXTENSION IF NOT EXISTS citext;

CREATE TABLE accounts (
  id            uuid PRIMARY KEY,
  username      citext NOT NULL UNIQUE
                CHECK (username ~ '^[A-Za-z0-9_-]{3,20}$'),
  -- Argon2id PHC string, never plaintext and never reversible (SEC-2).
  password_hash text NOT NULL,
  email         citext NOT NULL UNIQUE,
  -- NULL means the account is pending and cannot log in (SEC-19).
  email_verified_at timestamptz,
  created_at    timestamptz NOT NULL DEFAULT now(),
  deleted_at    timestamptz
);

CREATE TABLE sessions (
  id           uuid PRIMARY KEY,
  account_id   uuid NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  -- SHA-256 of the 256-bit token; the raw token is never stored (SEC-6).
  token_hash   bytea NOT NULL UNIQUE,
  created_at   timestamptz NOT NULL DEFAULT now(),
  last_seen_at timestamptz NOT NULL DEFAULT now(),
  -- Default is 30 days absolute (SEC-6); the application sets it explicitly.
  expires_at   timestamptz NOT NULL,
  revoked_at   timestamptz
);
CREATE INDEX sessions_account_idx ON sessions (account_id);