-- Revert 0028: sessions and their live updates go.
DROP TRIGGER workspace_sessions_event ON workspace_sessions;
DROP FUNCTION pedagog_session_event();
DROP TRIGGER attempts_event ON attempts;
DROP FUNCTION pedagog_attempt_event();
DROP TABLE workspace_sessions;
