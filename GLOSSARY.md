# Pedagog

The words for courses, assignments, submissions and grading, as staff, students and the code use them.

## Language

### Builds and grading

**Build**:
One attempt to turn an uploaded version of an assignment into an image that grades submissions, validated against the reference solution.
_Avoid_: Image, version (for the whole thing)

**Current build**:
The build of an assignment that grades its new submissions. There is at most one per assignment, and it can be any earlier usable build, not only the newest.
_Avoid_: Active build, latest build

**Regrade**:
Grading a submission again on the current build, replacing the results it shows.
_Avoid_: Rerun, re-evaluate

**Outdated**:
Said of results graded on a build that isn't the assignment's current build, even when that build's files are identical. Outdated results still count until the submission is regraded.
_Avoid_: Stale, old results

### Submissions

**Counting submission**:
The one submission of a student's that counts for an assignment: their latest, unless staff activated an earlier one and nothing newer has arrived since.
_Avoid_: Active submission, chosen submission

**Activation**:
Staff making one of a student's submissions the counting submission even though it isn't their latest. It lasts until a newer submission arrives or staff go back to the latest.
_Avoid_: Pinning, selecting, choosing a submission

**Counted time**:
The time a submission counts as sent, used for lateness and for which submission is latest. Usually when it arrived; staff choose it when they submit for a student, and can change it afterwards.
_Avoid_: Submission time, timestamp

**Arrival time**:
When a submission actually reached pedagog. It never changes, and only staff see it once the counted time has been changed.
_Avoid_: Upload time, created time
