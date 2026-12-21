-- A session: one pod's lifetime for a workspace attempt. The api makes the
-- row when a student starts (it waits in `session_queue` for room); jobs'
-- sessions controller makes its pod and sets `ready_at` when it's ready,
-- and removes the pod once `stopped_at` is set. At most one live (not
-- stopped) session per attempt, and per host.
CREATE TABLE workspace_sessions (
    id              BIGSERIAL PRIMARY KEY,
    attempt_id      BIGINT NOT NULL REFERENCES attempts (id) ON DELETE CASCADE,
    -- The code in its host: <assignment>-<host>.<session domain>.
    host            TEXT NOT NULL CHECK (host ~ '^[a-z0-9]{4}$'),
    pod             TEXT,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    ready_at        TIMESTAMPTZ,
    stopped_at      TIMESTAMPTZ,
    stop_reason     TEXT CHECK (stop_reason IN ('ended', 'idle', 'stopped', 'restarted', 'lost', 'failed')),
    -- When code-server last had a tab, as the daemon reports it.
    last_heartbeat  TIMESTAMPTZ,
    -- The daemon's session-scoped token (its blake3 hash), once it has one.
    token_hash      TEXT UNIQUE,
    -- Newest tab wins: the hash of the newest tab's cookie.
    tab_nonce       TEXT,
    -- The one-time link that gives a tab its cookie, until used or expired.
    link_hash       TEXT,
    link_expires_at TIMESTAMPTZ,
    CHECK ((stopped_at IS NULL) = (stop_reason IS NULL))
);
CREATE UNIQUE INDEX workspace_sessions_live ON workspace_sessions (attempt_id)
    WHERE stopped_at IS NULL;
CREATE UNIQUE INDEX workspace_sessions_live_host ON workspace_sessions (host)
    WHERE stopped_at IS NULL;
CREATE INDEX workspace_sessions_by_attempt ON workspace_sessions (attempt_id, id DESC);

-- Live updates: a session's or an attempt's change is a student's
-- (`what`: "session"), so the pages refetch.
CREATE FUNCTION pedagog_attempt_event() RETURNS trigger AS $$
BEGIN
    IF TG_OP = 'INSERT' OR ROW(NEW.state, NEW.ready_at, NEW.added_minutes, NEW.end_override,
                               NEW."grant", NEW.ended_at)
        IS DISTINCT FROM ROW(OLD.state, OLD.ready_at, OLD.added_minutes, OLD.end_override,
                             OLD."grant", OLD.ended_at) THEN
        PERFORM pg_notify('pedagog_events', json_build_object(
            'kind', 'student',
            'assignment', NEW.assignment_id,
            'user', NEW.user_id,
            'what', 'session'
        )::text);
    END IF;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER attempts_event AFTER INSERT OR UPDATE ON attempts
    FOR EACH ROW EXECUTE FUNCTION pedagog_attempt_event();

CREATE FUNCTION pedagog_session_event() RETURNS trigger AS $$
BEGIN
    IF TG_OP = 'INSERT' OR ROW(NEW.pod, NEW.ready_at, NEW.stopped_at)
        IS DISTINCT FROM ROW(OLD.pod, OLD.ready_at, OLD.stopped_at) THEN
        PERFORM pg_notify('pedagog_events', json_build_object(
            'kind', 'student',
            'assignment', a.assignment_id,
            'user', a.user_id,
            'what', 'session'
        )::text)
        FROM attempts a WHERE a.id = NEW.attempt_id;
    END IF;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER workspace_sessions_event AFTER INSERT OR UPDATE ON workspace_sessions
    FOR EACH ROW EXECUTE FUNCTION pedagog_session_event();
