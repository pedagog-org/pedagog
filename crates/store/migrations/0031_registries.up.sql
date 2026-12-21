-- The registries an admin turned on. jobs runs each one's interface (a
-- Deployment and a Service in pedagog-registries) from `image`, with `env`,
-- and after its rollout a test call sets `state` to ready, or to failed with
-- the `reason`. The api sets `state` back to starting whenever it changes
-- `image` or `env`. Disabling deletes the row, and jobs removes the
-- interface.
CREATE TABLE registries (
    id         TEXT PRIMARY KEY CHECK (id ~ '^[a-z]([a-z0-9-]{0,38}[a-z0-9])?$'),
    image      TEXT NOT NULL CHECK (image <> ''),
    -- The interface's own variables, as a JSON object of strings.
    env        JSONB NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(env) = 'object'),
    enabled_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    enabled_by BIGINT REFERENCES users (id) ON DELETE SET NULL,
    state      TEXT NOT NULL DEFAULT 'starting' CHECK (state IN ('starting', 'ready', 'failed')),
    reason     TEXT,
    CHECK ((state = 'failed') = (reason IS NOT NULL))
);
