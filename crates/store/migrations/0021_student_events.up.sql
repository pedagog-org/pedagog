-- Live updates for what isn't a run or build status: anything that changes a
-- student's standing writes a History entry, so one trigger there announces
-- it (`student`); a release or a date edit announces the assignment.
CREATE FUNCTION pedagog_student_event() RETURNS trigger AS $$
BEGIN
    PERFORM pg_notify('pedagog_events', json_build_object(
        'kind', 'student',
        'assignment', NEW.assignment_id,
        'user', NEW.user_id,
        'what', NEW.kind
    )::text);
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER submission_history_event AFTER INSERT ON submission_history
    FOR EACH ROW EXECUTE FUNCTION pedagog_student_event();

CREATE FUNCTION pedagog_assignment_event() RETURNS trigger AS $$
BEGIN
    IF NEW.released_at IS DISTINCT FROM OLD.released_at
        OR NEW.date_overrides IS DISTINCT FROM OLD.date_overrides THEN
        PERFORM pg_notify('pedagog_events', json_build_object(
            'kind', 'assignment',
            'assignment', NEW.id,
            'released', NEW.released_at IS NOT NULL
        )::text);
    END IF;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER assignments_event AFTER UPDATE OF released_at, date_overrides ON assignments
    FOR EACH ROW EXECUTE FUNCTION pedagog_assignment_event();
