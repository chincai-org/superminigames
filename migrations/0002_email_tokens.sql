-- 0002_email_tokens.sql: verification and reset tokens (T3.8, PLAN 2.3,
-- SEC-19, SEC-20).
--
-- A token is 256 random bits from the OS CSPRNG and is stored only as its
-- SHA-256, so a database dump yields no usable link (SEC-19, SEC-20). `kind`
-- splits the two lives; both are single use (`used_at`) and time-bounded
-- (`expires_at`), and deleting the account deletes its tokens (SEC-14).

CREATE TABLE email_tokens (
  id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  account_id uuid NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  kind       text NOT NULL CHECK (kind IN ('verify', 'reset')),
  -- SHA-256 of the token; the raw token is never stored (SEC-19, SEC-20).
  token_hash bytea NOT NULL UNIQUE,
  -- 24 hours for `verify`, 30 minutes for `reset` (SEC-19, SEC-20).
  expires_at timestamptz NOT NULL,
  used_at    timestamptz,
  created_at timestamptz NOT NULL DEFAULT now()
);
-- The "invalidate the older token" and "resend" paths scan one account's kind.
CREATE INDEX email_tokens_account_kind_idx ON email_tokens (account_id, kind);
