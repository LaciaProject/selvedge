-- Tracks whether a user was already auto-provisioned a personal account on
-- first OIDC login, so removing them from an account does not recreate one.
ALTER TABLE users ADD COLUMN auto_provisioned BOOLEAN NOT NULL DEFAULT FALSE;
