-- Stores the raw ID token for sessions that were created via OIDC login. For
-- all sessions that were not created via OIDC login, this is `null`.

alter table user_sessions
    add column oidc_id_token text;
