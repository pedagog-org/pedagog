-- Revert 0030: the sessions' entries go with their kinds.
DELETE FROM submission_history
 WHERE kind IN ('time_added', 'end_set', 'stopped', 'continued', 'ended', 'restarted');
ALTER TABLE submission_history DROP CONSTRAINT submission_history_kind_check;
ALTER TABLE submission_history ADD CONSTRAINT submission_history_kind_check
    CHECK (kind IN ('arrived', 'retimed', 'activated', 'deactivated', 'activation_ended',
                    'regraded'));
