#!/usr/bin/env python3
"""Check a course's panels before uploading them: python3 check.py design1.yml

Fails on anything that isn't declared. Then, since a config only knows the assignment it's on, draws
every panel on many made-up ones: due around every date in the constants, and called every name in
them. It does that for staff and students, with and without data. PROPOSED: Pedagog would do this at
upload, on the real one.

Say which assignment it's on to see it drawn: --id m1 --due 2027-03-12

With that:
         --as students     draw it as students see it
         --data data.json  draw it with real values instead of made-up ones
         --variables       print what each variable is there instead
         --input NAME      print exactly what a fetch would send there, such as summary
Without:
         --flow            print what is fetched, in order, and what uses it
         --tests ids.txt   the test ids that exist, one per line
"""

import argparse
import datetime as dt
import json
import re
import sys
from pathlib import Path

import jsonschema
import yaml

STAFF = {"instructor", "grader"}
ROLES = STAFF | {"staff", "students"}
PER = ["course", "assignment", "team", "student", ["team", "assignment"], ["student", "assignment"]]
SHOW = {"tasks": {"done"}, "text": {"history"}, "checklist": {"done", "where"}, "files": set(), "builds": set(),
        "list": {"where", "columns", "open"}, "map": set()}
NARROW = {"only_on", "empty", "folded"}
LIMITS = {"from": lambda v, at: v >= at, "after": lambda v, at: v > at, "until": lambda v, at: v <= at, "before": lambda v, at: v < at}
ELEMENTS = {"alert": {"title", "tone", "points"}, "items": None, "facts": None, "table": {"columns", "rows"}, "text": None}
ITEM = {"title", "subtitle", "text", "meter", "show", "empty"} | SHOW["list"]
PROVIDED = {"builds"}
FIELDS = {"connectors": {"use", "options", "secret"}, "panels": {"title", "release", "sections", "use", "with"}, "templates": {"inputs", "checks", "sections", "panel", "data"},
          "data": {"type", "per", "read", "write", "names", "checks", "groups", "in", "heading", "note", "label", "paths", "fields", "of", "fetch", "refresh"}}
TOP = {"include", "course", "constants", "variables", "panels", *FIELDS}
VALUES = {"string": str, "integer": int, "number": (int, float), "bool": bool, "date": dt.date, "url": str}
SAMPLE = {"string": "Sample", "integer": 1, "number": 1, "bool": True, "date": dt.date(2027, 3, 1), "url": "https://example.com/team/code", "diff": "+ sample"}
TEAM = {"id": "sample", "name": "Sample team", "members": [{"id": "ana", "name": "Ana"}, {"id": "ben", "name": "Ben"}]}
# The words a field can be. `date` means a date fits too, and `list` that it's a list of them.
WORDS = {"release": (["visible", "hidden", "after_end", "after_publish"], "date"), "names": (["hidden", "shown", "never"],),
         "history": (["hidden", "last", "all"],), "done": (["show", "hide"],), "tone": (["info", "warn"],), "folded": ([True, False],),
         "when": (["submitted", "daily", "changed"], "date", "list"), "by": (["instructor", "grader", "staff"], "list")}
REF = re.compile(r"\$\{([^}]*)\}")


class Problem(Exception):
    pass


class Row(dict):
    """A row with declared fields. Missing values are blank, undeclared ones are mistakes."""
    fields = ()


class Map(dict):
    """Looked up by a name. Names that aren't there yet are blank."""
    blank = None


class Circle(Problem):
    pass


class Found(Row):
    """What `find` found, with its index or key."""


def matches(thing, where, strict=True):
    """Whether something's fields are all what `where` says. An empty value never matches. In a
    panel, an empty limit would quietly show or hide the wrong things, so there it's a mistake."""
    for field, want in where.items():
        have = thing.get(field)
        if isinstance(want, dict):
            if not want or set(want) - set(LIMITS):
                raise Problem(f"{field} can be compared with {', '.join(LIMITS)}, not {', '.join(map(str, set(want) - set(LIMITS))) or 'nothing'}")
            for name, at in want.items():
                if at is None:
                    if strict:
                        raise Problem(f"{field}: {name} is empty here; give what it uses an `else`")
                    return False
                if not isinstance(at, (dt.date, int, float)) or isinstance(at, bool):
                    raise Problem(f"{field}: {name} should be a date or a number, not {words(at)}")
                if have is None:
                    return False
                if isinstance(have, dt.date) != isinstance(at, dt.date) or not isinstance(have, (dt.date, int, float)):
                    raise Problem(f"{field}: {words(have)} can't be compared with {words(at)}")
                if not LIMITS[name](have, at):
                    return False
        elif want == "none":
            if have:
                return False
        elif want is None or not (want in have if isinstance(have, list) else have == want):
            return False
    return True


def known_words(item, env=None):
    """Whether fields with a few possible values have one of them."""
    for field, (can, *also) in WORDS.items():
        if field not in item:
            continue
        given = fill(item[field], env) if env else item[field]
        if ("list" in also) != isinstance(given, list):
            raise Problem(f"{field} should be {'a list' if 'list' in also else 'one value, not a list'}")
        for one in given if "list" in also else [given]:
            if not (isinstance(one, type(can[0])) and one in can or "date" in also and type(one) is dt.date):
                known = [words(c) if isinstance(c, str) else str(c).lower() for c in can]
                given = str(one).lower() if isinstance(one, bool) else words(one) or "empty"
                raise Problem(f"{field} can't be {given}; it can be {', '.join(known)}" + (" or a date" if "date" in also else ""))


def known_fields(where, fields, what):
    if odd := set(where) - set(fields):
        raise Problem(f"{what} has no field {', '.join(sorted(odd))}; it has {', '.join(sorted(fields))}"
                      + (f". Limits go under a field, such as {next((f for f in fields if f not in ('index', 'key')), 'value')}" if odd & set(LIMITS) else ""))


def things(inside):
    """A list, or names with values, as rows that all have the same fields."""
    if not isinstance(inside, (list, dict)):
        raise Problem(f"can't look in {words(inside) or 'something empty'}; it isn't a list")
    at, pairs = ("key", inside.items()) if isinstance(inside, dict) else ("index", enumerate(inside))
    rows = [Row({at: name, **(thing if isinstance(thing, dict) else {"value": thing})}) for name, thing in pairs]
    fields = tuple(dict.fromkeys(f for row in rows for f in row)) or (at, "value")
    for row in rows:
        row.fields = fields
    return rows


def find(given, env):
    look = fill({k: v for k, v in given.items()}, env)
    if odd := set(look) - {"in", "where", "pick", "else"}:
        raise Problem(f"find has no field {', '.join(sorted(odd))}; it can have in, where, pick, else")
    if look.get("pick", "first") not in ("first", "last"):
        raise Problem("pick should be first or last")
    inside, where = look.get("in"), look.get("where", {})
    rows = [] if inside is None else things(inside)
    fields = rows[0].fields if rows else ()
    if rows:
        known_fields(where, fields, "what it looks in")
    hits = [row for row in rows if matches(row, where, strict=False)]
    for field in (f for f, want in where.items() if isinstance(want, dict) and isinstance(inside, list)):
        order = [row[field] for row in rows if row.get(field) is not None]
        if order != sorted(order):
            raise Problem(f"compares {field} in a list that isn't in order of {field}, so first and last could be wrong")
    found = Found(hits[0 if look.get("pick", "first") == "first" else -1] if hits else {})
    found.fields = (*fields, "value", *(look["else"] if isinstance(look.get("else"), dict) else ()))
    if not hits:
        found.missed = True
        if "else" in look:
            found.update(look["else"] if isinstance(look["else"], dict) else {"value": look["else"]})
    return found


def settle(named, env, kind):
    """Each is worked out when it's first needed, so they can use each other in any order."""
    ready, busy = {}, []
    def work(name):
        if name in busy:
            raise Circle(f"{kind}s go in a circle: {' needs '.join([*busy[busy.index(name):], name])}")
        if name not in ready:
            busy.append(name)
            try:
                given = named[name]
                ready[name] = find(given["find"], env) if kind == "variable" and isinstance(given, dict) and "find" in given else fill(given, env)
            except Circle:
                raise
            except Problem as problem:
                raise Problem(f"{problem} (in the {kind} {name})") from None
            finally:
                busy.pop()
        return ready[name]
    env.update({name: (lambda n=name: work(n)) for name in named})
    return env


class Parts(dict):
    """Everything one run got. It's used a part at a time."""


def value(expression, env):
    text = expression.strip()
    move = re.fullmatch(r"(.+?)\s+([+-])\s+(\d+)\s+(day|week)s?", text)
    found, rest = lookup(move[1] if move else text, env, expression)
    if rest:
        raise Problem(f"can't read ${{{expression}}}")
    if isinstance(found, Found) and "value" in found.fields and ("value" in found or not found):
        # A plain value, such as a date, can be used without saying `.value`.
        found = found.get("value")
    if isinstance(found, Parts):
        raise Problem(f"${{{expression}}} has several parts; say which: {', '.join(f'{text}.{part}' for part in found)}")
    if move and found is not None:
        if not isinstance(found, dt.date):
            raise Problem(f"${{{expression}}}: {move[1]} isn't a date")
        found += (1 if move[2] == "+" else -1) * dt.timedelta(**{move[4] + "s": int(move[3])})
    return found


def lookup(text, env, whole):
    start = re.match(r"[A-Za-z_][\w-]*", text)
    if not start:
        raise Problem(f"can't read ${{{whole}}}")
    if start[0] not in env:
        raise Problem(f"${{{whole}}} uses {start[0]}, which isn't declared")
    found, text = env[start[0]], text[start.end():]
    if callable(found):
        found = found()
    while text[:1] in (".", "["):
        if text[0] == "[":
            key, text = lookup(text[1:], env, whole)
            if step := re.match(r"\s*([+-])\s*(\d+)\s*(?=\])", text):
                key = key + int(step[1] + step[2]) if isinstance(key, int) else None
                text = text[step.end():]
            if text[:1] != "]":
                raise Problem(f"${{{whole}}} is missing a ]")
            text = text[1:]
        else:
            key = re.match(r"[\w-]*", text[1:])[0]
            text = text[1 + len(key):]
        if found is None or key is None:
            found = None
        elif isinstance(found, Map):
            found = found.get(key, found.blank)
        elif isinstance(found, dict):
            if key not in (found.fields or found if isinstance(found, Row) else found):
                raise Problem(f"${{{whole}}}: there is no {key}")
            found = found.get(key)
        elif isinstance(found, list) and isinstance(key, int):
            found = found[key] if 0 <= key < len(found) else None
        else:
            raise Problem(f"${{{whole}}}: {key} can't be looked up there")
    return found, text


def words(found, key=""):
    """A value inside other text. Dates read naturally, except in ids."""
    if found is None:
        return ""
    if isinstance(found, (list, dict)):
        return json.dumps(found, default=str, ensure_ascii=False)
    return f"{found:%B} {found.day}" if isinstance(found, dt.date) and key != "id" else str(found)


def fill(item, env, key=""):
    if isinstance(item, dict):
        # What a row opens to is filled in for each row, once there is one.
        return {k: v if k == "open" or (k == "checks" and "key" in item) else fill(v, env, k) for k, v in item.items()}
    if isinstance(item, list):
        return [fill(v, env, key) for v in item]
    if not isinstance(item, str):
        return item
    whole = REF.fullmatch(item)
    return value(whole[1], env) if whole else REF.sub(lambda m: words(value(m[1], env), key), item)


def inputs_given(inputs, given, env):
    """The values for a template's inputs, with what's already specified for any left out."""
    made = {**{k: v["value"] for k, v in inputs.items() if "value" in v}, **fill(given, env)}
    for name, found in made.items():
        kind = inputs[name]["type"]
        if kind in VALUES and found is not None and (not isinstance(found, VALUES[kind]) or (kind in ("integer", "number") and isinstance(found, bool))):
            raise Problem(f"{name} should be a {kind}, not {words(found)}")
    return made


def expand(items, kind, templates, env):
    """Unroll `use` and `for` in a list."""
    out = []
    for item in items:
        loop = re.fullmatch(r"for (\w+) in \$\{([^}]+)\}", str(next(iter(item))))
        if "use" in item:
            template = templates.get(item["use"])
            if template is None:
                raise Problem(f"uses the template {item['use']}, which isn't declared")
            if kind not in template:
                raise Problem(f"uses the template {item['use']} in a list of {kind}, but it has none")
            inputs, given = template.get("inputs", {}), {**item.get("with", {})}
            given = set({**{k: 0 for k, v in inputs.items() if "value" in v}, **given})
            wanted = set(inputs)
            if given != wanted:
                raise Problem(f"uses the template {item['use']} with {sorted(given) or 'nothing'}, but it needs {sorted(wanted) or 'nothing'}")
            out += expand(template[kind], kind, templates, {**env, **inputs_given(inputs, item.get("with", {}), env)})
        elif loop:
            rows = value(loop[2], env)
            if rows is not None and not isinstance(rows, (list, dict)):
                raise Problem(f"`for` needs a list, and {loop[2]} isn't one")
            for each in things(rows) if isinstance(rows, dict) else rows or []:
                out += expand(item[next(iter(item))], kind, templates, {**env, loop[1]: each})
        elif "items" in item and kind == "sections":
            out.append({**fill({k: v for k, v in item.items() if k != "items"}, env), "items": expand(item["items"], "items", templates, env), "env": env})
        else:
            out.append({**fill(item, env), **({"env": env} if kind in ("sections", "items", "groups") else {})})
    return out


def names_in(item):
    """The first name in every ${...}, which is what something depends on."""
    if isinstance(item, dict):
        found = {n for v in item.values() for n in names_in(v)}
        found |= {n for k in item for n in names_in(str(k))}
        return found | ({item["show"]} if isinstance(item.get("show"), str) else set())
    if isinstance(item, list):
        return {n for v in item for n in names_in(v)}
    if not isinstance(item, str):
        return set()
    found = {n for ref in REF.findall(item) for n in re.findall(r"(?:^|\[)\s*([A-Za-z_][\w-]*(?:\.[\w-]+)?)", ref)}
    return found | {n.split(".")[0] for n in found}


KINDS = {"object": "a map", "array": "a list", "string": "text", "number": "a number", "integer": "a number", "boolean": "true or false", "null": "empty"}


def plain(item):
    """As the schema sees it, where a date is text."""
    if isinstance(item, dict):
        return {str(k): plain(v) for k, v in item.items()}
    return [plain(v) for v in item] if isinstance(item, list) else item.isoformat() if isinstance(item, dt.date) else item


def wrong_shape(path):
    """What the schema finds: something missing, a list where text belongs, and so on."""
    schema = json.loads(Path(__file__).with_name("schema.json").read_text())
    files = [path, *([path.parent / inside] if isinstance(inside := read_yaml(path).get("include"), str) else [])]
    return list(dict.fromkeys(say(error) for file in files for error in jsonschema.Draft7Validator(schema).iter_errors(plain(read_yaml(file)))))


def say(error):
    """A schema error in a sentence. Where several shapes are allowed, it's about the closest one."""
    path = list(error.absolute_path)
    while error.context:
        tries = {}
        for inner in error.context:
            tries.setdefault(inner.schema_path[0], []).append(inner)
        if all(len(t) == 1 and t[0].validator == "type" and not t[0].path for t in tries.values()):
            kinds = dict.fromkeys(KINDS[k] for t in tries.values() for k in ([t[0].validator_value] if isinstance(t[0].validator_value, str) else t[0].validator_value))
            return f"{spot(path)}: should be {' or '.join(kinds)}, not {kind_of(error.instance)}"
        # A loop without a `for`, the wrong `type` of data, or the wrong kind of thing altogether, is
        # further off than a wrong field.
        loops = isinstance(error.instance, dict) and any(field.startswith("for ") for field in error.instance)
        far = lambda t: (any(e.validator == "type" and not e.path or list(e.path) == ["type"] or not loops and "patternProperties" in e.schema for e in t),
                         sum(e.validator == "required" for e in t), len(t))
        error = max(min(tries.values(), key=far), key=lambda e: len(e.path))
        path += list(error.path)
    given, rule = error.instance, error.validator_value
    if error.validator == "required":
        problem = f"needs {' and '.join(field for field in rule if field not in given)}"
    elif error.validator == "additionalProperties" and isinstance(given, dict):
        fields = error.schema.get("properties", {})
        problem = f"has no field {', '.join(sorted(set(given) - set(fields)))}; it can have {', '.join(fields)}"
    elif error.validator == "type":
        rule = [rule] if isinstance(rule, str) else rule
        problem = f"should be {' or '.join(dict.fromkeys(KINDS[r] for r in rule))}, not {kind_of(given)}"
    elif error.validator in ("enum", "const"):
        problem = f"can't be {given}; it can be {', '.join(map(str, rule if isinstance(rule, list) else [rule]))}"
    elif error.validator in ("minItems", "minProperties"):
        problem = "needs at least one"
    elif error.validator == "pattern":
        problem = f"can't be {given}" + (f"; it should be like {error.schema['description']}" if "description" in error.schema else "")
    else:
        problem = error.message
    return f"{spot(path)}: {problem}"


def spot(path):
    return "".join(f"[{p}]" if isinstance(p, int) else f".{p}" for p in path).lstrip(".") or "the file"


def kind_of(given):
    return next(KINDS[name] for name, kind in (("null", type(None)), ("boolean", bool), ("object", dict), ("array", list), ("string", str), ("number", (int, float))) if isinstance(given, kind))


def checked(path, **options):
    """A course, and everything wrong with it. The schema knows the shapes, and the course what they
    mean. Where both find something, the course says it better."""
    shape = wrong_shape(path)
    try:
        course = Course(path, **options)
        course.check()
    except Exception:
        if not shape:
            raise
        course = Course.__new__(Course)
        course.errors, course.warnings = [], []
    course.errors = course.errors or shape
    return course


def read_yaml(path):
    """A file's contents, or what's wrong with it in a line someone can act on."""
    try:
        found = yaml.safe_load(path.read_text())
    except OSError:
        sys.exit(f"error: {path.name}: can't be read")
    except yaml.YAMLError as problem:
        mark = getattr(problem, "problem_mark", None)
        sys.exit(f"error: {path.name}:{mark.line + 1 if mark else 1}: isn't valid YAML: {getattr(problem, 'problem', problem)}")
    except ValueError as problem:
        sys.exit(f"error: {path.name}: has a date that doesn't exist ({problem})")
    if not isinstance(found, dict):
        sys.exit(f"error: {path.name}: should be fields with values, such as `course:`")
    return found


class Course:
    def __init__(self, path, tests=None, real=None, on=None):
        self.open = on
        self.errors, self.warnings, self.tests, self.real = [], [], tests, real
        self.folder, self.config = path.parent, {}
        files = [read_yaml(path)]
        if "include" in files[0]:
            files.append(read_yaml(self.folder / files[0]["include"]))
        if len(files) > 1 and "panels" in files[1]:
            del files[1]["panels"]
            self.errors.append(f"{files[0]['include']}: can't have panels, because those show on screen. Make them templates with `panel`, and use them in {path.name}")
        for file in files:
            for field, given in file.items():
                if isinstance(given, dict):
                    for name in set(given) & set(self.config.get(field, {})):
                        self.errors.append(f"{field}.{name}: is declared in both files")
                    self.config.setdefault(field, {}).update(given)
                else:
                    self.config[field] = given
        part = lambda name: dict(self.config.get(name, {}))
        self.data, self.panels, self.templates, self.connectors = part("data"), part("panels"), part("templates"), part("connectors")
        self.wanted = []
        self.errors += [f"templates.{name}: {problem}" for name, template in self.templates.items() if (problem := self.wrong_inputs(template))]
        for name in [] if self.errors else [n for n in self.panels if n != "layout"]:
            self.panels[name] = self.trying(f"panels.{name}", lambda: self.include(self.panels[name], name)) or {"title": name, "sections": []}
        self.parts = {}
        for name, data in list(self.data.items()):
            if "fetch" in data:
                fetch = self.trying(f"data.{name}", lambda: self.read_fetch(data, name))
                del self.data[name]
                if fetch:
                    data = {**data, **{k: v for k, v in fetch["form"].items() if k in ("type", "fields", "of")}}
                if fetch and isinstance(fetch["get"], str):
                    self.data[name] = {**data, "fetch": fetch}
                elif fetch:
                    # A list: each thing in it is a part, such as work.commits.
                    self.parts[name] = {**data, "fetch": fetch}
        self.layout, self.constants, self.variables = self.panels.pop("layout", []), part("constants"), part("variables")
        self.settle_constants()
        for name in {"assignment", "team", "row", "group", "check", "templates"} & {*self.constants, *self.variables, *self.data}:
            self.errors.append(f"{name}: is a built-in name, so it can't be yours too")
        for name in (set(self.constants) & set(self.variables)) | (set(self.data) & {*self.constants, *self.variables}):
            self.errors.append(f"{name}: is declared twice, as two different things")
        self.pages, self.checks, self.order, self.recipes, self.state, self.seen = [], {}, [], {}, "filled", set()

    def wrong_inputs(self, template):
        for name, one in template.get("inputs", {}).items():
            if not isinstance(one, dict) or "type" not in one:
                return f"the input {name} needs a type"
            kinds = {*VALUES, *SHOW} - {"builds"}
            if one["type"] not in kinds:
                return f"the input {name} can't be {one['type']}; it can be {', '.join(sorted(kinds))}"
            fits = {"type", "value"} if one["type"] in VALUES else {"type", "data", *({"fields", "of", "for"} if one["type"] in ("list", "map") else ())}
            if odd := set(one) - fits:
                return f"the input {name} is a {one['type']}, so it can have {' and '.join(sorted(fits))}, not {', '.join(sorted(odd))}"
            if one["type"] not in VALUES and "panel" not in template:
                return f"the input {name} is data, which only a template with a panel can be given"
            if {"fields", "of", "for"} & set(one):
                try:
                    self.form(one, ("data",))
                except Problem as problem:
                    return f"the input {name}: {problem}"
        return "only a template with a panel can have data" if "data" in template and "panel" not in template else None

    def include(self, panel, where):
        """A panel, from its template if it uses one. Inputs are put in before anything else looks at
        it, so what it shows, and who can see that, is checked by its real name."""
        if "use" not in panel:
            if "with" in panel:
                raise Problem("has `with` but no `use`")
            return panel
        if extra := set(panel) - {"use", "with", "title", "release"}:
            raise Problem(f"uses a template, so it can't have its own {', '.join(sorted(extra))}")
        have = [name for name, template in self.templates.items() if "panel" in template]
        if panel["use"] not in have:
            raise Problem(f"uses {panel['use']}, which isn't a template with a panel; those are {', '.join(have) or 'none'}")
        template = self.templates[panel["use"]]
        made = template["panel"]
        if odd := set(made) - {"title", "release", "sections"}:
            raise Problem(f"the template {panel['use']} has a panel with {', '.join(sorted(odd))}; it can have title, release, sections")
        if missing := {"title", "sections"} - set(made):
            raise Problem(f"the template {panel['use']} has a panel with no {' or '.join(sorted(missing))}")
        inputs, own = template.get("inputs", {}), panel.get("with", {})
        if odd := set(own) - set(inputs):
            raise Problem(f"{panel['use']} doesn't take {', '.join(sorted(odd))}; it takes {', '.join(inputs) or 'nothing'}")
        given = {**{k: v.get("data", v.get("value")) for k, v in inputs.items() if {"data", "value"} & set(v)}, **own}
        if missing := [k for k in inputs if k not in given]:
            raise Problem(f"{panel['use']} needs " + ", ".join(f"{k} ({inputs[k]['type']})" for k in missing))
        for name, one in inputs.items():
            if one["type"] not in VALUES:
                if not isinstance(given[name], str) or "${" in given[name]:
                    raise Problem(f"{name} should be the name of some data, not {words(given[name])}")
                self.wanted.append((where, name, given[name], one))
            elif not isinstance(given[name], VALUES[one["type"]]) and not REF.fullmatch(str(given[name])):
                raise Problem(f"{name} should be a {one['type']}, not {words(given[name])}")
        def put(item):
            if isinstance(item, dict):
                return {put(k): put(v) for k, v in item.items()}
            if isinstance(item, list):
                return [put(v) for v in item]
            if not isinstance(item, str):
                return item
            whole = REF.fullmatch(item)
            if whole and whole[1].strip() in given:
                return given[whole[1].strip()]
            def one(ref):
                start = re.match(r"\s*([A-Za-z_][\w-]*)", ref[1])
                if not start or start[1] not in given:
                    return ref[0]
                name, rest = start[1], ref[1][start.end():]
                inner = REF.fullmatch(str(given[name]))
                if inner:
                    return "${" + inner[1] + rest + "}"
                if inputs[name]["type"] not in VALUES:
                    return "${" + given[name] + rest + "}"
                if not rest.strip():
                    return words(given[name])
                return words(value(name + rest, {name: given[name]}))
            if whole and (start := re.match(r"\s*([A-Za-z_][\w-]*)", whole[1])) and start[1] in given and inputs[start[1]]["type"] in VALUES and not REF.search(str(given[start[1]])):
                return value(whole[1], {start[1]: given[start[1]]})
            return REF.sub(one, item)
        shown, carried = put(made), {name: put(data) for name, data in template.get("data", {}).items()}
        for name in {one["data"] for k, one in inputs.items() if "data" in one and given[k] != one["data"]} & set(carried):
            # Replaced by something else, so it isn't needed unless the rest still uses it.
            if name not in names_in(shown) | {n for other, data in carried.items() if other != name for n in names_in(data)}:
                del carried[name]
        for name, data in carried.items():
            if name in self.data:
                raise Problem(f"the template {panel['use']} has its own data called {name}, and there already is some")
            self.data[name] = self.config.setdefault("data", {})[name] = data
        return {**{k: v for k, v in panel.items() if k in ("title", "release")} , **{k: put(v) for k, v in made.items() if k not in panel}}

    def settle_constants(self):
        """Any order, and one can use another, or another part of itself."""
        waiting = []
        def leaves(item, path):
            for key, inner in list(item.items() if isinstance(item, dict) else enumerate(item)):
                if isinstance(inner, (dict, list)):
                    leaves(inner, f"{path}.{key}")
                elif isinstance(inner, str) and "${" in inner:
                    waiting.append((item, key, f"{path}.{key}"))
        leaves(self.constants, "constants")
        moved, problems = True, {}
        while waiting and moved:
            moved, problems = False, {}
            for spot in list(waiting):
                item, key, path = spot
                try:
                    plain = [fill("${" + re.sub(r"\s+[+-]\s+\d+\s+(day|week)s?$", "", ref.strip()) + "}", self.constants) for ref in REF.findall(item[key])]
                    if any("${" in str(found) for found in plain):
                        continue
                    item[key] = fill(item[key], self.constants)
                except Problem as problem:
                    problems[path] = problem
                    continue
                waiting.remove(spot)
                moved = True
        for path, problem in problems.items():
            self.errors.append(f"{path}: {problem}")
        if waiting and not problems:
            self.errors.append(f"{', '.join(path for _, _, path in waiting)}: these go in a circle, or need something that does")

    def form(self, given, also=()):
        """A type as written: its kind, and its fields with what's allowed in each."""
        if not isinstance(given, dict) or given.get("type") not in ("text", "list", "map"):
            raise Problem("should have a type: text, list or map")
        if odd := set(given) - {"type", "fields", "of", "for", *also}:
            raise Problem(f"has no {', '.join(sorted(odd))}; a type can have type, fields or of, and for")
        if given["type"] == "text":
            return {"type": "text"}
        if ("fields" in given) == ("of" in given):
            raise Problem(f"is a {given['type']}, so it needs either fields or of")
        if "for" in given and (given["type"] != "map" or not REF.fullmatch(str(given["for"]))):
            raise Problem("`for` is only for a map, and should be a list, such as ${team.members}")
        full = {}
        for name, one in given.get("fields", {"": given.get("of")}).items():
            one = one if isinstance(one, dict) else {"type": one}
            if one.get("type") not in {*SAMPLE, "list"}:
                raise Problem(f"a field can't be {one.get('type')}; it can be {', '.join([*SAMPLE, 'list'])}")
            if odd := set(one) - {"type", "info", "from", "until"}:
                raise Problem(f"the field {name} has no {', '.join(sorted(odd))}; it can have type, info, from, until")
            if {"from", "until"} & set(one) and one["type"] not in ("integer", "number"):
                raise Problem(f"the field {name} is a {one['type']}, so it can't have from or until")
            full[name] = one
        return {"type": given["type"], "full": full, **({"fields": {k: v["type"] for k, v in full.items()}} if "fields" in given else {"of": full[""]["type"]}), **({"for": given["for"]} if "for" in given else {})}

    def schema(self, form, env):
        """A type as JSON Schema, the usual way to describe one to an API."""
        if form["type"] == "text":
            return {"type": "string"}
        kinds = {"integer": {"type": "integer"}, "number": {"type": "number"}, "bool": {"type": "boolean"}, "date": {"type": "string", "format": "date"}, "list": {"type": "array", "items": {"type": "string"}}}
        def one(field):
            return {**kinds.get(field["type"], {"type": "string"}), **({"description": field["info"]} if "info" in field else {}),
                    **({"minimum": field["from"]} if "from" in field else {}), **({"maximum": field["until"]} if "until" in field else {})}
        row = {"type": "object", "properties": {k: one(v) for k, v in form["full"].items()}, "required": list(form["full"]), "additionalProperties": False} if "fields" in form else one(form["full"][""])
        if form["type"] == "list":
            return {"type": "array", "items": row}
        if "for" not in form:
            return {"type": "object", "additionalProperties": row}
        over = value(REF.fullmatch(form["for"])[1], env) or []
        if not isinstance(over, list) or any(not isinstance(each, dict) or "id" not in each for each in over):
            raise Problem(f"{form['for']} should be a list of things with an id")
        return {"type": "object", "properties": {each["id"]: row for each in over}, "required": [each["id"] for each in over], "additionalProperties": False}

    def about(self, env):
        """Templates as words, for telling a model what to return and how it will be shown."""
        typed = lambda one: json.dumps(self.schema(self.form(one, ("data",)), env)) if one["type"] in ("text", "list", "map") and (one["type"] == "text" or {"fields", "of"} & set(one)) else one["type"]
        return {name: {"inputs": {k: typed(v) for k, v in template.get("inputs", {}).items()},
                       **({"panel": yaml.safe_dump(template["panel"], sort_keys=False, allow_unicode=True, width=10**6).rstrip()} if "panel" in template else {})}
                for name, template in self.templates.items()}

    def joined(self, fetch, known):
        """The connector's options and the fetch's. The fetch's win, or go after if the recipe says so."""
        first, then = self.connectors[fetch["from"]].get("options", {}), fetch.get("options", {})
        return {**first, **{k: f"{first[k].rstrip()}\n\n{v}" if known.get(k, {}).get("adds") and first.get(k) else v for k, v in then.items()}}

    def asks(self, fetch):
        """Whether anything this run gets comes back in a form the config sets."""
        return any(self.getter({**fetch, "get": get}).get("returns") == "declared" for get in self.gets(fetch["run"]))

    def read_fetch(self, data, name):
        fetch = data["fetch"]
        if not isinstance(fetch, dict) or not {"connector", "get"} <= set(fetch):
            raise Problem("fetch needs a connector, and what to get from it")
        if odd := set(fetch) - {"connector", "get", "options", "using", "response_format"}:
            raise Problem(f"fetch has no field {', '.join(sorted(odd))}; it can have connector, get, options, using, response_format")
        if misplaced := {"type", "fields", "of"} & set(data):
            raise Problem(f"is fetched, so {' and '.join(sorted(misplaced))} should go in its fetch, under `response_format`")
        returns = fetch.get("response_format", {})
        if linked := re.fullmatch(r"\$\{\s*templates\.([\w-]+)\.inputs\.(\w+)\s*\}", str(returns)):
            returns = self.templates.get(linked[1], {}).get("inputs", {}).get(linked[2])
            if returns is None:
                raise Problem(f"response_format is {fetch['response_format']}, and there's no such input")
            returns = {k: v for k, v in returns.items() if k != "data"}
        try:
            returns = self.form(returns) if returns else {}
        except Problem as problem:
            raise Problem(f"response_format {problem}") from None
        options, piped = fetch.get("options", {}), {used.split(".")[-1]: f"${{{used}}}" for used in fetch.get("using", [])}
        if twice := set(piped) & set(options):
            raise Problem(f"gives {', '.join(sorted(twice))} in both using and options")
        return {"get": fetch["get"], "from": fetch["connector"], "run": name, "options": {**piped, **options}, "form": returns}

    # ------------------------------------------------------------------ values
    def env(self, page=None):
        env = {**self.constants, "team": TEAM, **({"assignment": {"id": page["id"], "due": page["due"]}} if page else {}),
                **{name: (lambda n=name: self.sample(n)) for name in self.data if "." not in name},
                **{name: (lambda n=name: Parts({k.split(".")[1]: self.sample(k) for k in self.data if k.startswith(n + ".")})) for name in self.parts}}
        env["templates"] = lambda: self.about(env)
        return self.with_variables(env)

    def with_variables(self, env):
        return settle(self.variables, env, "variable")

    def shape(self, name):
        """Its type, and its fields or what its rows are, from the data or the connector's recipe."""
        data = self.data[name]
        if "fetch" in data:
            returns = self.getter(data["fetch"]).get("returns")
            if returns != "declared":
                return returns
        return data

    def sample(self, name):
        """What `${name}` is worth: real if given, otherwise made up, or blank if nothing is saved yet."""
        shape = self.shape(name)
        fields, kind = shape.get("fields"), shape.get("type")
        def row(values):
            made = Row(values)
            made.fields = tuple(fields)
            return made
        def dated(values):
            return {k: dt.date.fromisoformat(v) if fields and fields.get(k) == "date" and isinstance(v, str) else v for k, v in values.items()}
        person = TEAM["members"][0]["id"]
        made = row({k: [person] if t == "list" else SAMPLE[t] for k, t in fields.items()}) if fields else SAMPLE[shape.get("of", "string")]
        if self.real is not None and name in self.real:
            given = self.real[name]
            one = lambda v: row(dated(v)) if fields else v
            if kind == "map" or isinstance(given, dict):
                made_map = Map({k: [one(x) for x in v] if isinstance(v, list) else one(v) for k, v in given.items()})
                made_map.blank = row({}) if fields and kind == "map" else None
                return made_map
            return [one(v) for v in given] if isinstance(given, list) else given
        if kind == "map":
            out = Map({} if self.state == "empty" else {person: made})
            out.blank = row({}) if fields else None
            return out
        out = ([] if self.state == "empty" else [made]) if kind == "list" else (None if self.state == "empty" else SAMPLE["string"])
        per = self.data[name]["per"]
        return Map({m["id"]: out for m in TEAM["members"]}) if "student" in ([per] if isinstance(per, str) else per) else out

    # ------------------------------------------------------------------ checking
    def trying(self, where, action):
        try:
            return action()
        except Problem as problem:
            message = f"{where}: {problem}"
            if message not in self.errors:
                self.errors.append(message)

    def known(self):
        """Misspelled fields, and words YAML reads as true or false, such as `on`."""
        def odd(item, path):
            for key, inner in item.items() if isinstance(item, dict) else enumerate(item) if isinstance(item, list) else ():
                if isinstance(key, bool):
                    self.errors.append(f"{path}: YAML reads one of its fields as {str(key).lower()}; on, off, yes and no need quotes")
                odd(inner, f"{path}.{key}" if isinstance(item, dict) and path else str(key) if not path else path)
        odd(self.config, "")
        for field in set(self.config) - TOP:
            self.errors.append(f"{field}: isn't a field")
        for part, fields in FIELDS.items():
            for name, given in self.config.get(part, {}).items():
                if name != "layout" and isinstance(given, dict):
                    for field in {f for f in given if isinstance(f, str)} - fields:
                        self.errors.append(f"{part}.{name}: has no field {field}; it can have {', '.join(sorted(fields))}")

    def check(self):
        self.known()
        self.pages = [self.open] if self.open else self.tries()
        if self.errors or not self.check_variables():
            return
        for name in self.connectors:
            self.trying(f"connectors.{name}", lambda: self.load(name))
        for name, data in self.parts.items():
            recipe = self.recipes.get(data["fetch"]["from"])
            if recipe is None and data["fetch"]["from"] not in self.connectors:
                self.errors.append(f"data.{name}: fetches from {data['fetch']['from']}, which isn't declared")
            for get in data["fetch"]["get"] if recipe else []:
                self.data[f"{name}.{get}"] = {**data, "fetch": {**data["fetch"], "get": get}}
        for name, data in self.data.items():
            self.trying(f"data.{name}", lambda: self.check_data(name, data))
        if self.errors:
            return
        self.trying("data", self.sort)
        for name in self.connectors:
            self.trying(f"connectors.{name}", lambda: self.check_connector(name))
        for name in self.order:
            self.trying(f"data.{name}", lambda: self.check_fetch(name))
        for name, template in self.templates.items():
            if len({"checks", "sections", "panel"} & set(template)) != 1:
                self.errors.append(f"templates.{name}: needs one of checks, sections or panel")
            # Otherwise who can see it would be checked before its real name is known.
            if "panel" not in template and re.search(r"'show': '[^']*\$\{", str(template)):
                self.errors.append(f"templates.{name}: only a template with a panel can be given what to show")
        for where, name, data, one in self.wanted:
            kind = one["type"]
            if data in self.parts:
                self.errors.append(f"panels.{where}: {name} is given {data}, which has several parts; say which")
            elif data not in self.data:
                self.errors.append(f"panels.{where}: {name} is given {data}, which isn't declared")
            elif (real := self.shape(data)["type"]) != kind:
                self.errors.append(f"panels.{where}: {name} needs {kind}, and {data} is {real}")
            elif "fields" in one:
                have, need = self.shape(data).get("fields", {}), self.form(one, ("data",))["fields"]
                if wrong := [f"{k} ({v})" for k, v in need.items() if have.get(k) != v]:
                    self.errors.append(f"panels.{where}: {name} needs {', '.join(wrong)}, which {data} doesn't have")
        rows = self.layout if isinstance(self.layout, list) else [None]
        if not all(isinstance(row, list) and 1 <= len(row) <= 4 for row in rows):
            self.errors.append("layout: should be a list of rows, each a list of 1 to 4 panels, such as - [meetings, milestones]")
            return
        placed = [name for row in rows for name in row]
        for name in dict.fromkeys(placed):
            if name not in self.panels:
                self.errors.append(f"layout: shows the panel {name}, which isn't declared")
            elif placed.count(name) > 1:
                self.errors.append(f"layout: shows the panel {name} twice")
        for name, panel in self.panels.items():
            for page in self.pages:
                self.trying(f"panels.{name}", lambda: known_words(panel, self.env(page)))
            for section in self.trying(f"panels.{name}", lambda: self.sections(panel, self.pages[0])) or []:
                self.trying(f"panels.{name}", lambda: self.check_section(section))
        if not self.errors:
            for page in self.pages:
                if self.errors:
                    break       # one is enough to see what's wrong
                for self.state in ("empty", "filled"):
                    for viewer in ("staff", "students"):
                        self.trying(f"on {page['id']}, due {words(page['due'])}, as {viewer}", lambda: self.draw(page, viewer))
        if not self.errors:
            self.look()

    def check_variables(self):
        """Once each, before anything uses them, and on every assignment."""
        for name in self.variables:
            for page in self.pages:
                try:
                    self.env(page)[name]()
                except Problem as problem:
                    inner = re.search(r"\(in the variable (\w+)\)", str(problem))
                    where = inner[1] if inner else name
                    said = f"variables.{where}: {re.sub(r' .in the variable .*', '', str(problem))}"
                    if said not in self.errors:
                        self.errors.append(said)
                    break
        return not self.errors

    def tries(self):
        """A config only knows the assignment it's on, and it has to work on any. So pretend to be
        on many: due on, just before and just after every date in the constants, and called every
        name in them, or something unknown."""
        days, names = set(), {"anything"}
        def walk(item):
            if isinstance(item, dt.date):
                days.update(item + dt.timedelta(days=n) for n in (-1, 0, 1))
            for inner in item.values() if isinstance(item, dict) else item if isinstance(item, list) else ():
                walk(inner)
            if isinstance(item, dict):
                names.update(str(name) for name, inner in item.items() if isinstance(inner, dict))
        for given in self.constants.values():
            walk(given)
        for panel in self.panels.values():
            names.update(str(name).replace("*", "x") for section in panel.get("sections", []) for name in section.get("only_on", []))
        return [{"id": name, "due": day} for name in sorted(names) for day in sorted(days) or [dt.date(2027, 3, 12)]]

    def is_on(self, section, page):
        return any(re.fullmatch(re.escape(name).replace(r"\*", ".*"), page["id"]) for name in section.get("only_on", ["*"]))

    def load(self, name):
        use = self.connectors[name]["use"]
        folder = self.folder / use if use.startswith("./") else self.folder / "recipes/connectors" / use.replace(":", "/")
        if not (folder / "recipe.yaml").exists():
            raise Problem(f"there is no connector recipe {use}")
        recipe = yaml.safe_load((folder / "recipe.yaml").read_text())
        for get, made in recipe["gets"].items():
            if not (folder / made["run"]).exists():
                raise Problem(f"{use} gets {get} with {made['run']}, which isn't there")
        self.recipes[name] = {**recipe, "folder": folder}
        secret = "secret" in self.connectors[name]
        if secret and recipe.get("secret", "none") == "none":
            raise Problem(f"{use} doesn't take a secret")
        if not secret and recipe.get("secret") == "required":
            raise Problem(f"{use} needs a secret")

    def getter(self, fetch):
        recipe = self.recipes.get(fetch["from"])
        if recipe is None:
            raise Problem(f"fetches from {fetch['from']}, which isn't declared")
        if fetch["get"] not in recipe["gets"]:
            raise Problem(f"{fetch['from']} can't get {fetch['get']}; it can get {', '.join(recipe['gets'])}")
        return recipe["gets"][fetch["get"]]

    def check_data(self, name, data):
        if data.get("type", None if "fetch" in data else "nothing") not in {None, *SHOW} - {"builds"}:
            raise Problem(f"type can't be {data.get('type', 'left out')}; it can be {', '.join(k for k in SHOW if k != 'builds')}")
        for kind in [*data.get("fields", {}).values(), *([data["of"]] if "of" in data else [])]:
            if kind not in SAMPLE and kind != "list":
                raise Problem(f"a field can't be {kind}; it can be {', '.join([*SAMPLE, 'list'])}")
        if data["per"] not in PER:
            raise Problem(f"per can't be {data['per']}")
        known_words(data)
        if unknown := set(data.get("refresh", {})) - {"when", "by"}:
            raise Problem(f"refresh has no field {sorted(unknown)[0]}; it can have when and by")
        for page in self.pages:
            known_words(data.get("refresh", {}), self.env(page))
        if inside := [p for p in data.get("paths", []) if p.startswith("/") or ".." in p.split("/")]:
            raise Problem(f"paths are inside what was submitted, so {inside[0]} can't be one")
        for field in ("read", "write"):
            if unknown := set(data.get(field, [])) - ROLES:
                raise Problem(f"{field} has {sorted(unknown)}, which aren't roles")
        all_roles = lambda names: {"instructor"} | set(names) - {"staff"} | (STAFF if "staff" in names else set())
        if not all_roles(data.get("write", [])) <= all_roles(data["read"]):
            raise Problem("some people can write it but not read it")
        if "students" in data.get("write", []) and data["per"] in ("course", "assignment"):
            raise Problem(f"students can't write it, because with per: {data['per']} every team shares it")
        if "fetch" in data:
            if "write" in data:
                raise Problem("is fetched, so nobody can write it")
            set_here, known = "type" in data or "fields" in data or "of" in data, self.getter(data["fetch"]).get("returns")
            if known == "declared" and not ("type" in data and (data["type"] == "text" or "fields" in data or "of" in data)):
                raise Problem("its fetch needs a `response_format`, because the connector can't know what will come back")
            if known != "declared" and set_here and not self.asks(data["fetch"]):
                raise Problem("its fetch can't have a `response_format`, because its connector already sets that")
        elif "write" not in data and data.get("type") != "files":
            raise Problem("needs write or fetch, or it would always be empty")
        if data.get("type") == "checklist":
            self.checks[name] = self.read_checks(data)

    def uses(self, name):
        """The data a fetched piece of data needs first, including through its connector."""
        fetch = self.data[name].get("fetch")
        return sorted((names_in(fetch.get("options", {})) | names_in(self.connectors[fetch["from"]].get("options", {}))) & set(self.data)) if fetch else []

    def sort(self):
        done, path = [], []
        def visit(name):
            if name in path:
                raise Problem(f"{' needs '.join([*path[path.index(name):], name])}, which goes in a circle")
            if name in done:
                return
            path.append(name)
            for other in self.uses(name):
                visit(other)
            path.pop()
            done.append(name)
        for name in self.data:
            visit(name)
        self.order = [name for name in done if "fetch" in self.data[name]]
        self.runs = list(dict.fromkeys(self.data[name]["fetch"]["run"] for name in self.order))

    def params(self, known, given, where):
        if known == "any":
            return
        if unknown := set(given) - set(known):
            raise Problem(f"{where} has no {', '.join(sorted(unknown))}; it takes {', '.join(known) or 'nothing'}")
        if missing := {k for k, p in known.items() if "default" not in p} - set(given):
            raise Problem(f"{where} needs {', '.join(sorted(missing))}")
        kinds = {"bool": bool, "int": int, "str": str, "date": dt.date, "list": list, "map": dict}
        for name, given_value in given.items():
            # Values made from ${...} are only known once there is data.
            if "${" not in str(given_value) and not (isinstance(given_value, kinds[known[name]["type"]]) and isinstance(given_value, bool) == (known[name]["type"] == "bool")):
                raise Problem(f"{where} {name} should be {dict(bool='true or false', int='a number', str='text', date='a date', list='a list', map='a map')[known[name]['type']]}, not {words(given_value) or 'empty'}")
            for one in given_value if "of" in known[name] and isinstance(given_value, list) else ():
                if not isinstance(one, dict) or len(one) != 1 or not set(one) <= set(known[name]["of"]):
                    raise Problem(f"{where} each of {name} should be {' or '.join(known[name]['of'])}, and its text")

    def check_connector(self, name):
        given = self.connectors[name].get("options", {})
        self.params(self.recipes[name].get("params", {}), given, self.connectors[name]["use"])
        self.on_every_page(given)

    def on_every_page(self, item):
        """It has to work on every assignment, not only the first."""
        for page in self.pages:
            try:
                fill(item, self.env(page))
            except Problem as problem:
                raise Problem(f"{problem}, on {page['id']}, due {words(page['due'])}") from None

    def gets(self, run):
        """Everything one run gets."""
        return list(self.parts[run]["fetch"]["get"]) if run in self.parts else [self.data[run]["fetch"]["get"]]

    def takes(self, fetch):
        """The options of everything one run gets."""
        every = [self.getter({**fetch, "get": get}).get("params", {}) for get in self.gets(fetch["run"])]
        return "any" if "any" in every else {k: p for params in every for k, p in params.items()}

    def check_fetch(self, name):
        data, fetch = self.data[name], self.data[name]["fetch"]
        self.params(self.takes(fetch), fetch.get("options", {}), f"{fetch['from']}, getting {' and '.join(self.gets(fetch['run']))},")
        self.on_every_page(fetch.get("options", {}))
        for other in self.uses(name):
            if "students" in data["read"] and "students" not in self.data[other]["read"]:
                raise Problem(f"students can read it, but it's made from {other}, which they can't")

    def given(self, name, page, values):
        """What a connector's script gets in input.json."""
        self.real, fetch = values, self.data[name]["fetch"]
        recipe, env = self.recipes[fetch["from"]], self.env(page)
        own = self.takes(fetch)
        known = {**recipe.get("params", {}), **({} if own == "any" else own)}
        form = self.schema(fetch["form"], env) if self.asks(fetch) else None
        return {"get": self.gets(fetch["run"]), **({"response_format": form} if form else {}), **{k: p["default"] for k, p in known.items() if "default" in p}, **{k: v for k, v in fill(self.joined(fetch, known), env).items() if v is not None}}

    def read_checks(self, data):
        env, out = self.env(), []
        if "in" in data and "groups" not in data:
            raise Problem("`in` is where groups are looked up, but it has no groups")
        rows = things(fill(data["in"], env)) if "in" in data else []
        if rows and "key" not in rows[0].fields:
            raise Problem("`in` should be names with values, so a key can be looked up")
        found = {row["key"]: row for row in rows}
        for group in data.get("groups", []):
            if "checks" in group and "key" not in group:
                raise Problem("a group has no key")
        groups = expand(data["groups"], "groups", self.templates, env) if "groups" in data else [{"checks": data["checks"], "env": env}]
        for group in groups:
            key, own = group.get("key"), {k: v for k, v in group.items() if k not in ("checks", "env")}
            if "groups" in data and key is None:
                raise Problem("a group has no key")
            if "in" in data and key not in found:
                raise Problem(f"a group has the key {key}, which isn't in {data['in']}; it has {', '.join(found)}")
            made = Row({**found.get(key, {}), **own})
            made.fields = tuple(dict.fromkeys([*(rows[0].fields if rows else ()), *own]))
            if taken := {"id", "text", "from", "done", "checks"} & set(made.fields):
                raise Problem(f"a group can't have a field called {', '.join(sorted(taken))}, because checks use it")
            inside = {**group["env"], "group": made}
            for check in expand(group["checks"], "checks", self.templates, inside):
                check = Row({**made, **check, "id": f"{key}.{check['id']}" if key else check["id"]})
                check.fields = tuple(dict.fromkeys([*made.fields, *check]))
                if check["id"] in {c["id"] for c in out}:
                    raise Problem(f"two checks have the id {check['id']}")
                test = str(check.get("from", "")).removeprefix("tests.")
                if test and self.tests is not None and test not in self.tests:
                    raise Problem(f"{check['id']}: there is no test with the id {test}")
                out.append(check)
        every = tuple(dict.fromkeys(f for check in out for f in check.fields))
        for check in out:
            check.fields = every
        # Words around them, which can use any field.
        for check in out:
            group = Row({k: v for k, v in check.items()})
            if "groups" in data:
                own = next(g for g in groups if g["key"] == check["key"])
                group = Row({**found.get(check["key"], {}), **{k: v for k, v in own.items() if k not in ("checks", "env")}})
            group.fields = every
            check.around = {part: words(fill(data.get(part, ""), {**env, "group": group, "check": check})) for part in ("heading", "note", "label")}
        return out

    def sections(self, panel, page):
        return expand(panel["sections"], "sections", self.templates, self.env(page))

    def check_section(self, section):
        known_words(section, section.get("env"))
        if not isinstance(section.get("only_on", []), list):
            raise Problem(f"only_on should be a list, such as [{words(section['only_on'])}]")
        element = next((e for e in ELEMENTS if e in section and not (e == "text" and "show" in section)), None)
        if element:
            if extra := set(section) - {"title", "env", element} - NARROW:
                raise Problem(f"a section with {element} can't have {', '.join(sorted(extra))}")
            if ELEMENTS[element] and (extra := set(section[element]) - ELEMENTS[element]):
                raise Problem(f"{element} can't have {', '.join(sorted(extra))}")
            if element == "alert":
                known_words(section[element], section.get("env"))
            for item in section["items"] if element == "items" else []:
                if extra := set(item) - ITEM - {"env"}:
                    raise Problem(f"an item can't have {', '.join(sorted(extra))}")
                if "show" in item:
                    self.check_show(item)
            return
        if "show" not in section:
            raise Problem(f"a section needs show, or one of {', '.join(ELEMENTS)}")
        self.check_show(section, {"title"} | NARROW)

    def check_show(self, item, also=ITEM):
        name = item["show"]
        known_words(item, item.get("env"))
        if not isinstance(name, str):
            raise Problem("show needs the name of some data; if a template is given it, it's missing from the template's inputs")
        if name in self.parts:
            raise Problem(f"shows {name}, which has several parts; say which: {', '.join(n for n in self.data if n.startswith(name + '.'))}")
        if name not in self.data and name not in PROVIDED:
            raise Problem(f"shows {name}, which isn't declared")
        shape = self.shape(name) if name in self.data else {"type": name}
        kind = shape["type"]
        if extra := set(item) - {"show", "env"} - also - SHOW[kind] | (set(item) & SHOW["list"] - SHOW[kind]):
            raise Problem(f"{name} is {kind}, which can't have {', '.join(sorted(extra))}")
        if kind == "checklist" and name in self.checks:
            known_fields(item.get("where", {}), {*self.checks[name][0].fields, "done"} - {"text", "from"}, name)
        if kind == "list":
            fields = shape.get("fields", {})
            known_fields(item.get("where", {}), fields or ("value",), name)
            known_fields(item.get("columns", []), fields, name)
            if "open" in item:
                row = Row({k: [] if t == "list" else SAMPLE[t] for k, t in fields.items()})
                row.fields = tuple(fields)
                self.check_show({**fill(item["open"], {**item["env"], "row": row}), "env": item["env"]}, {"empty"})

    def look(self):
        """Things that aren't wrong, but are worth a look."""
        shown = {n for p in self.panels.values() for n in names_in(p)} | {n for t in self.templates.values() for n in names_in(t)}
        piped = {n for name in self.order for n in self.uses(name)}
        for name in sorted(set(self.data) - shown - piped):
            self.warnings.append(f"data.{name}: isn't used anywhere" + (", but it's still fetched" if "fetch" in self.data[name] else ""))
        for name, given in self.variables.items():
            if isinstance(given, dict) and "find" in given and "else" not in given["find"]:
                missed = [p for p in self.pages if getattr(self.env(p)[name](), "missed", False)]
                if missed:
                    self.warnings.append(f"variables.{name}: can be empty, such as on {missed[0]['id']}, due {words(missed[0]['due'])}")
        for name, checks in self.checks.items():
            if not self.open and (never := [c["id"] for c in checks if (name, c["id"]) not in self.seen]):
                self.warnings.append(f"data.{name}: nothing ever shows {', '.join(never)}")
        if self.tests is None:
            self.warnings.append("test ids weren't checked; pass them with --tests")

    # ------------------------------------------------------------------ drawing
    def hidden(self, raw, viewer):
        """Anything made from data students can't read stays hidden from them, whatever the panel says."""
        return viewer == "students" and any("students" not in self.data[n]["read"] for n in names_in(raw) & set(self.data))

    def draw(self, page, viewer="staff"):
        lines = []
        for panel in self.panels.values():
            if viewer == "students" and panel.get("release", "hidden") == "hidden":
                continue
            heading = [f"\n[{panel['title']}]"]
            for raw in panel["sections"]:
                parts = self.templates[raw["use"]]["sections"] if "use" in raw else [raw]
                for part in parts:
                    if self.hidden(part, viewer):
                        continue
                    for section in expand([part], "sections", self.templates, self.env(page)):
                        if not self.is_on(section, page):
                            continue
                        body = self.draw_section(section)
                        if any("${" in line for line in body):
                            raise Problem(f"{section.get('title', panel['title'])} still has an unfilled value")
                        if body:
                            lines += heading + [section.get("title", "") + (" (folded)" if section.get("folded") else "")]
                            lines += [f"  {line}" for line in body]
                            heading = []
        return [line for line in lines if line.strip()]

    def draw_section(self, section):
        if "alert" in section:
            points = section["alert"].get("points") or []
            return [f"! {section['alert']['title']}", *(f"  - {p}" for p in points)] if points else []
        if "items" in section:
            out = []
            for item in section["items"]:
                body = self.draw_show(item) if "show" in item else []
                if "show" in item and not body and item.get("empty") == "hide":
                    continue
                meter = item.get("meter", {})
                label = "" if not meter else meter["labels"][int(meter["value"])] if isinstance(meter["value"], (int, float)) and 0 <= meter["value"] < len(meter["labels"]) else "Unknown"
                out += [" ".join(x for x in (item["title"], f"[{label}]" if label else "") if x)]
                out += [f"  {line}" for line in (item.get("subtitle"), item.get("text"), *body) if line]
            return out
        if "text" in section:
            return str(section["text"]).splitlines()
        if "facts" in section:
            return [f"{k}: {words(v)}" for k, v in section["facts"]]
        if "table" in section:
            return [" | ".join(map(words, row)) for row in [section["table"]["columns"], *section["table"]["rows"]]]
        return self.draw_show(section)

    def draw_show(self, section):
        name, where = section["show"], section.get("where", {})
        empty = section.get("empty", "Nothing to show.")
        nothing = [] if empty == "hide" else [empty]
        if name == "builds":
            return ["Nothing has been built yet."] if self.state == "empty" else ["✓ Linux, built in 41 s"]
        kind = self.shape(name)["type"]
        if kind == "files":
            return [p if self.state == "filled" else f"{p} isn't in this submission." for p in self.data[name]["paths"]]
        if kind == "checklist":
            return self.draw_checks(name, where, section.get("done") == "hide") or nothing
        found = self.sample(name)
        if kind != "list":
            return ["Nothing yet."] if self.state == "empty" else ["☐ Sample task" if kind == "tasks" else "Sample text"]
        rows = [r for v in found.values() for r in v or []] if isinstance(found, Map) else found
        fits = lambda row: matches(row if isinstance(row, Row) else {"value": row}, where)
        out = []
        for row in filter(fits, rows):
            out.append("· " + ("  ".join(words(row[c])[:60].split("\n")[0] for c in section.get("columns") or row.fields if row.get(c)) if isinstance(row, Row) else words(row)))
            if "open" in section:
                more = {**fill(section["open"], {**section["env"], "row": row}), "env": section["env"]}
                out += [f"    {line}" for line in self.draw_show({"empty": "hide", **more})]
        return out or nothing

    def draw_checks(self, name, where, hide=False):
        drawn, group, hidden = [], None, 0
        for check in self.checks[name]:
            done = self.state == "filled"
            if not matches({**check, "done": done}, where):
                continue
            self.seen.add((name, check["id"]))
            if hide and done:
                hidden += 1
                continue
            if check.get("key") != group:
                drawn += [line for line in (check.around["heading"], check.around["note"] and f"({check.around['note']})") if line]
            group = check.get("key")
            mark = ("✓" if done else "–") if "from" in check else ("☑" if done else "☐")
            drawn.append(f"{mark} {check['text']}" + (f" ({check.around['label']})" if check.around["label"] else ""))
        if hidden:
            drawn += [*([] if drawn else ["All done."]), f"Show {hidden} done"]
        return drawn


def main():
    args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    args.add_argument("course", type=Path)
    args.add_argument("--tests", type=Path)
    args.add_argument("--id")
    args.add_argument("--due", type=dt.date.fromisoformat)
    args.add_argument("--as", dest="viewer", choices=("staff", "students"), default="staff")
    args.add_argument("--data", type=Path)
    args.add_argument("--flow", action="store_true")
    args.add_argument("--variables", action="store_true")
    args.add_argument("--input")
    parser, args = args, args.parse_args()
    if bool(args.id) != bool(args.due):
        parser.error("give both --id and --due, or neither")
    if (args.variables or args.input) and not args.id:
        parser.error("say which assignment it's on, such as --id m1 --due 2027-03-12")
    course = checked(args.course, tests=set(args.tests.read_text().split()) if args.tests else None, on={"id": args.id, "due": args.due} if args.id else None)
    if args.flow and not course.errors:
        for run in course.runs:
            first = next(name for name in course.order if course.data[name]["fetch"]["run"] == run)
            uses = course.uses(first)
            print(f"{run}: {', '.join(course.gets(run))} from {course.data[first]['fetch']['from']}" + (f", using {', '.join(uses)}" if uses else ""))
    page = course.pages[0] if args.id and not course.errors else None
    if args.variables and not course.errors:
        def show(found):
            if isinstance(found, Found):
                return show(found["value"]) if set(found) == {"value"} or set(found) == {"value", "index"} else ", ".join(f"{k} {words(v)}" for k, v in found.items() if k != "value") or "empty"
            return ", ".join(map(words, found)) if isinstance(found, list) else words(found) or "empty"
        env = course.env(page)
        for name in course.variables:
            print(f"{name}: {show(env[name]())}")
    if args.input and not course.errors:
        if args.input in course.runs:
            first = next(name for name in course.order if course.data[name]["fetch"]["run"] == args.input)
            sent = course.given(first, page, json.loads(args.data.read_text()) if args.data else None)
            class Plain(yaml.SafeDumper):
                pass
            Plain.add_representer(str, lambda d, s: d.represent_scalar("tag:yaml.org,2002:str", s, style="|" if "\n" in s else None))
            if "response_format" in sent:
                print("response_format, as JSON Schema:\n" + json.dumps(sent.pop("response_format"), indent=2) + "\n")
            print(yaml.dump(json.loads(json.dumps(sent, default=str)), sort_keys=False, allow_unicode=True, width=10**6, Dumper=Plain))
        else:
            print(f"Nothing is fetched as {args.input}. These are: {', '.join(course.runs)}.")
    elif page and not args.variables and not args.flow and not course.errors:
        course.state, course.real = "filled", json.loads(args.data.read_text()) if args.data else None
        print("\n".join(course.draw(page, args.viewer)))
    for kind, messages in (("error", course.errors), ("warning", course.warnings)):
        for message in messages:
            print(f"{kind}: {message}")
    print(f"{args.course.name}: {len(course.errors)} errors, {len(course.warnings)} warnings" + ("" if course.errors else f"; drew it on {len(course.pages)} made-up assignments" if not page else ""))
    sys.exit(1 if course.errors else 0)


if __name__ == "__main__":
    main()
