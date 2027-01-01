import sorts
from pedagog_pytest import ExtraCredit, Score, rubric_item

@rubric_item("Sorts", points=70, id="sort")
def test_sort(score: Score):
    with score.check(points=70, reason="numbers"):
        assert sorts.sort([3, 1, 2]) == [1, 2, 3]

@rubric_item("Handles an empty list", points=30, id="empty")
def test_empty(score: Score):
    with score.check(points=30, reason="empty"):
        assert sorts.sort([]) == []

@rubric_item("Sorts by a key", points=10, id="key", extra_credit=ExtraCredit.ATTEMPTED_WORK)
def test_key(score: Score):
    if not hasattr(sorts, "sort_by"):
        return
    score.attempt()
    with score.check(points=10, reason="by length"):
        assert sorts.sort_by(["bb", "a"], len) == ["a", "bb"]

@rubric_item("Leaves the input unchanged", points=5, id="pure", extra_credit=ExtraCredit.BONUS)
def test_pure(score: Score):
    v = [2, 1]
    sorts.sort(v)
    if v != [2, 1]:
        return
    with score.check(points=5, reason="input unchanged"):
        assert v == [2, 1]
