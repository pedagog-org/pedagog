-- Staff changes to a workspace attempt go in the student's History: time
-- added or taken away, an end set, stopped for later, continued, ended and
-- restarted (an attempt the clock or the student ends is recorded too).
ALTER TABLE submission_history DROP CONSTRAINT submission_history_kind_check;
ALTER TABLE submission_history ADD CONSTRAINT submission_history_kind_check
    CHECK (kind IN ('arrived', 'retimed', 'activated', 'deactivated', 'activation_ended',
                    'regraded', 'time_added', 'end_set', 'stopped', 'continued', 'ended',
                    'restarted'));
