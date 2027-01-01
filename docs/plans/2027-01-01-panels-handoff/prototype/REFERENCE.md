# Panels reference

**Proposed.** Pedagog can't read this format yet.

## Terms

| Term | Meaning |
|---|---|
| **Course** | One class in one semester, such as CEN4907C in Spring 2027. |
| **Assignment** | Anything a team submits or is graded on. A config only knows the one it's on. |
| **Constant** | A value you name once and use as `${name}`. |
| **Variable** | Like a constant, but worked out again for each assignment you open. |
| **Find** | Looks something up in a list, or in names with values. |
| **Submission** | The files handed in for an assignment. |
| **Data** | Something Pedagog saves, declared under `data` with a name. |
| **Entry** | One saved copy of some data, such as the greenhouse team's notes for week 9. |
| **History** | Earlier entries of the same data, from earlier assignments. |
| **Changes** | What was edited in one entry, by whom and when. Changes can be undone. |
| **Type** | What kind of data it is. The type decides what people can do with it and how it's drawn. |
| **Panel** | A card on the page, with a title and sections. Everything under `panels` shows, and nothing else does. |
| **Section** | One part of a panel. It shows one thing. |
| **Element** | How something is drawn, such as a checklist or a table. You never pick one; the type does. |
| **Template** | Checks, sections or a whole panel you write once and use in several places. It never shows by itself. |
| **Connector** | A way to reach something outside Pedagog, such as teams' repositories: a connector recipe plus your settings. |
| **Connector recipe** | The script that does the work, and what it needs to run. Pedagog maintains some, and you can write your own. |
| **Fetch** | Getting data through a connector, instead of someone typing it in. |
| **Pipe** | Data fetched using other data. |
| **Check** | One line in a checklist. Either people tick it or a test fills it in. |
| **Group** | Checks that belong together. It has a key, and gets its fields by looking that up. |
| **Release** | When students get a panel. |
| **Staff** | Instructors and graders. |

Pedagog has no idea what a check-in, a milestone or a deadline is. Those are names these files
chose for their own constants, variables and data.

These are easy to mix up:

- **Template and element:** a template is something you write to avoid repeating yourself. An element is what you see.
- **Connector and fetch:** a connector says how to get in. A fetch says what you want.
- **History and changes:** history is other weeks. Changes are edits to this one.
- **Release and read:** `read` is who may ever see the data. `release` is when students get the panel. They need both.
- **Task and check:** people add and remove tasks as they go. Checks are fixed in the config.

## Value types

What a single field can hold.

| Type | Example | Notes |
|---|---|---|
| string | `Defense booked with the stakeholder` | One line |
| Markdown | `Bring something that **runs**` | Only where people write, and in a `text` section |
| url | `https://github.com/priya-n/greenhouse` | |
| diff | `@@ -1 +1,2 @@ …` | Drawn in color |
| integer | `3` | A whole number |
| number | `20`, `2.5` | |
| true or false | `true` | |
| date | `2027-03-12` | The end of that day, in the course's time zone |
| name | `meeting-notes` | Lowercase letters, digits and hyphens |
| path | `docs/system.pdf` | Inside the submission or config folder; no `..` |
| role | `grader` | `instructor`, `grader`, `staff` or `students` |
| list | `[staff, students]` | |
| test | `tests.builds` | `tests.` and the id the test declares |

Anywhere a value goes, `${name}` fills one in, from your constants, your variables or these:

| Name | Type | |
|---|---|---|
| `assignment.id`, `assignment.due` | name, date | The one that's open, and when it's due for the course |
| any variable | what it works out to | |
| `team.id`, `team.name` | string | |
| `team.members` | list | Each has `id` and `name` |
| `row` | | The row being drawn, inside `open` |
| `group`, `check` | | Inside a `checklist`: the group or check being drawn, with all its fields |
| any `data` name | its value | Student data is a map by member id |

Use a dot for a field, and brackets to look something up: `${summary[member.id].text}`. If it isn't
there yet, nothing is drawn. Naming a field that isn't declared is an error.

- **Dates can be moved:** `${milestones.m1.due - 1 week}`, in days or weeks.
- **Dates inside text** read like "March 12". In an id, they stay `2027-03-12`.

## Finding things

`find` goes in a variable. It looks in a list, or in names with values.

```yaml
constants:
  first_day: 2027-01-11
  weeks: [2027-03-05, 2027-03-12, 2027-03-26]
variables:
  last_week:
    find:
      in: ${weeks}
      where:
        value:
          before: ${assignment.due}
      pick: last
      else: ${first_day}
```

On an assignment due March 26, `${last_week}` is March 12. On one due March 5, nothing is earlier,
so it's January 11.

| Field | Allowed | Default |
|---|---|---|
| `in` | a list, or names with values | |
| `where` | what has to match: any field, or `index`, `key` or `value`. See [Matching](#matching) | everything matches |
| `pick` | `first` or `last`, if several match | `first` |
| `else` | what to use if nothing matches | empty |

You get the thing it found, plus its `index`, counted from 0, or its `key`. So with a variable
`this_week`, the ones on either side are `${weeks[this_week.index - 1]}` and
`${weeks[this_week.index + 1]}`. If you know the name, skip `find`: `${milestones.m2.due}`, or
`${milestones[assignment.id].due}`.

| When | What happens |
|---|---|
| Nothing matches | It's the `else`. Without one it's empty, and the upload check warns you |
| The index goes past either end | Empty. It never wraps around to the other end |
| The assignment has no due date | No limit matches, so it's the `else` |
| A due date is between two entries, or a week was skipped | Works, since it compares dates instead of counting weeks |
| You compare a field in a list that isn't in order of that field | Error |
| A panel's limit turns out empty | Error, so it can't show everything by accident |
| A fetch option turns out empty | It's left out, and the recipe's own default is used |
| Two variables need each other | Error |
| A name is used twice, or is `assignment`, `team` or `row` | Error |
| A team has an extension | `${assignment.due}` is still the course's date, so every team sees the same weeks |

Variables are tried around every date in your constants, so a mistake on one week is found before then.
Add `--id m1 --due 2027-03-12 --variables` to print them for one.

## Data types

What you can declare under `data`.

| Type | Each entry holds | People can | Also needs |
|---|---|---|---|
| `tasks` | A list. Each has text, when it was added, and when it was done | Add, edit, tick, remove | `write` |
| `text` | Markdown, its author, and when it was written | Write, edit | `write` |
| `checklist` | For each check, who ticked it and when | Tick | `write`, and `checks` or `groups` |
| `files` | The files at those paths in the submission | Nothing | `paths` |
| `list` | Rows with the same fields, or plain values | Add, edit, remove, unless it's fetched | `fields` or `of`, and `write` or `fetch` |
| `map` | The same, looked up by a name | The same | The same |

Every type needs `per` and `read`.

Fetched data has `fetch` instead of `write`, and nobody can edit it. Its type and fields come from the
connector's recipe. `http:1` and `llm:1` can't know what will come back, so you say it in `response_format`.

| Field | Allowed | Default |
|---|---|---|
| `fetch.connector` | a connector | |
| `fetch.get` | one thing its recipe can get, or a list | |
| `fetch.options` | settings for what you get, from the recipe's `params` | each one's own |
| `fetch.using` | list of data to pipe in, each by its own name | |
| `fetch.response_format` | the type of an input, as `${templates.<name>.inputs.<input>}`, or a type written out | the recipe's |
| `refresh.when` | list of `submitted`, `daily`, `changed`, or dates | `[submitted, changed]` |
| `refresh.by` | list of `instructor`, `grader`, `staff` | `[instructor]` |

`per` is how many entries there are:

| `per` | One entry for each | Students can write |
|---|---|---|
| `course` | course | No, every team shares it |
| `assignment` | assignment | No, every team shares it |
| `team` | team | Yes |
| `student` | student | Yes, their own |
| `[team, assignment]` | team, at each assignment | Yes |
| `[student, assignment]` | student, at each assignment | Yes, their own |

### Checks and groups

A check has an `id` and `text`, and `from: tests.<test id>` if a test fills it in. Everything else on
it is yours: a date, points, a room.

A group has a `key` and its `checks`. With `in`, the key is looked up there, and the group gets every
field it finds. Each check gets its group's fields too, unless it has its own.

```yaml
constants:
  labs:
    lab-1: { topic: Logic gates, closes: 2027-01-22, room: NEB 281 }
data:
  sign-offs:
    type: checklist
    in: ${labs}
    heading: ${group.topic} in ${group.room}
    label: ${check.points} points
    groups:
      - key: lab-1
        checks:
          - { id: wired, text: Circuit is wired neatly, points: 2 }
```

| Field | What it's for | Default |
|---|---|---|
| `in` | names with values, where each key is looked up | each group only has its own fields |
| `heading` | text above each group | none |
| `note` | smaller text under it | none |
| `label` | text beside each check | none |

Pedagog doesn't know what `topic`, `closes` or `points` mean. `example-labs.yml` is the whole thing.

Pedagog provides one more thing to show without declaring it: `builds`, the build log for each
platform with its configuration.

## What can be drawn

### From data

| `show` a | Draws | With nothing yet | Options |
|---|---|---|---|
| `tasks` | Checkboxes with text you can click to edit, and a line to add one | "Add an action item" | `done` |
| `text` | Text that becomes a box when clicked, with earlier entries under History | "Nothing written" | `history` |
| `checklist` | Checkboxes | All unticked | `done`, `where` |
| `files` | A file list with a viewer for code, images and PDFs | "Isn't in this submission" | |
| `list` | One line per row. Clicking a row can open more | "Nothing to show." | `where`, `columns`, `open` |
| `map` | Used in templates, not shown by itself | | |
| `builds` | One log for each platform, open if it failed | "Nothing has been built yet" | |

Any section can also have:

| Field | Type | Default | |
|---|---|---|---|
| `title` | string | none | |
| `only_on` | list of assignment ids | all | Compared with the id of the assignment it's on. `*` stands for anything, as in `check-in-*` |
| `folded` | true or false | `false` | Starts closed, with a count |
| `empty` | `hide`, or text | "Nothing to show." | What to do when there's nothing |

### Matching

`where` works the same in `find` and in panels. Everything in it has to match.

| Write | Matches when the field |
|---|---|
| `<field>: value` | is this, or is a list that contains it |
| `<field>: none` | is empty |
| `<field>: { from: x }` | is x or later |
| `<field>: { after: x }` | is later than x |
| `<field>: { until: x }` | is x or earlier |
| `<field>: { before: x }` | is earlier than x |

Limits are for dates and numbers, and you can use two at once. You always name the field, so nothing
is guessed. Checks also have `done`, whether it's ticked or its test passed, and `key`, its group's.
A field nobody declared is an error.

Late, for example, is just a section, and it only shows when something is late. Finished checks would
be gone from it the moment they're ticked, so give them somewhere to go:

```yaml
- title: Late
  show: milestone-checks
  where:
    due:
      until: ${last_week}
    done: false
  empty: hide
- title: Done
  show: milestone-checks
  folded: true
  where:
    due:
      until: ${last_week}
    done: true
  empty: hide
```

When a section shows everything, finished or not, `done: hide` keeps the finished ones behind "Show 3 done".

For a `list`, `columns` picks the fields to show, and `open`
is what a row shows when clicked: another `show`, which can use `${row.…}`.

### Written in a section or template

Instead of `show`, a section can have one of these:

```yaml
- alert:                        # a box that stands out; hidden if it has no points
    title: Worth asking about
    tone: warn                  # info | warn
    points: ${questions}
- items:                        # a list; only title is needed
    - title: Priya
      subtitle: Radio protocol
      text: Wrote the packet format.
      meter:
        value: 3
        labels: [None found, Minor, Moderate, Major]
      show: work.commits        # a list, with its where, columns and open
- facts:                        # names and values
    - [Commits, 42]
- table:
    columns: [Folder, Files]
    rows:
      - [firmware, 12]
- text: Markdown, in **your** words.
```

In `items`, whatever `show` lists starts closed, behind a link such as "Show 5 commits".

None of them can hold HTML, scripts or styles.

## Connectors

### Recipes

A connector recipe is a folder with a `recipe.yaml` and its scripts. It's a new kind of Pedagog
recipe, so it's versioned and built like a toolchain.

| Part | Needed | For |
|---|---|---|
| `os` | yes | The OS recipe to start from |
| `gets` | yes | What it can fetch: a script, its `params`, and what it `returns` |
| `toolchains` | no | Languages, such as `python:3.12` |
| `packages` | no | Programs, such as `git` |
| `ingredients`, `steps` | no | Anything else, exactly as in other recipes |
| `params` | no | Settings every `get` shares |
| `secret` | no | `required`, `optional` or `none` (the default) |
| `network` | no | The only hosts it can reach; `none` by default |

Most need only a script. Add the others when a script isn't enough. Scripts are the last layer of the
image, so changing one rebuilds in seconds, and connectors with the same base share the rest.

A script reads `/pedagog/connector/input.json` and writes `output.json` beside it, with one entry for
each thing it was asked to `get`. Things with the same `run` script come from one run of it. It can keep files
in `cache/` between runs. If it fails, staff see the last line it printed.

| Recipe | Gets | |
|---|---|---|
| `git:1` | `commits`, `changes` | Any git remote, several at once |
| `llm:1` | `reply`, `conversation` | Talks with a language model and returns its last reply |
| `http:1` | `reply` | Sends JSON and returns the JSON reply |

### Talking with a language model

Setup goes on the connector, and is the same for every conversation. What you say goes on the fetch.

| On the connector | Allowed | Default |
|---|---|---|
| `url` | any service with the common chat address, up to but not including `/chat/completions` | |
| `model` | its name there | |
| `system` | standing instructions | none |
| `settings` | anything else the service takes, such as `temperature` | none |
| `format_by` | `api` or `message`: how it's told the `response_format` | `api` |
| `limit` | most characters to send | 200000 |
| `tries` | how many times to ask before failing | 3 |

On the fetch, `messages` is a list, in order:

```yaml
messages:
  - user: |
      Their commits: ${work.commits}
      What did each person work on?
  - user: Now summarize that for each person.
```

- **Each `user` message waits for a reply,** and the model sees everything said so far. Only the last reply is kept.
- **To show it an example,** put an `assistant` message under a `user` one. Nothing is asked there.
- **Lists are sent as JSON** wherever you write `${…}`. Nothing is sent unless you write it.
- **What the reply has to be** is in `response_format`. See below.
- **To add to `system`** for one conversation, put `system` in the fetch's `options` too. It goes after the connector's.
- **If the reply has the wrong form,** it's told what's wrong and asked again, up to `tries`.
- **It doesn't remember** other assignments or teams. Each fetch is a new conversation.
- **Get `conversation` too** to save everything that was said: `get: [reply, conversation]`.

#### The response format

Say what the panel needs once, on the template's input, and ask the model for exactly that:

```yaml
templates:
  contributions:
    inputs:
      summary:
        type: map
        for: ${team.members}
        fields:
          focus:
            type: string
            info: The area they worked on, in one to three words
          level:
            type: integer
            from: 0
            until: 3
        data: summary
    data:
      summary:
        fetch:
          response_format: ${templates.contributions.inputs.summary}
```

| In a type | What it does |
|---|---|
| `type` | `text`, `list` or `map` |
| `fields` | What each entry has: `string`, `integer`, `number`, `bool`, `date`, `url`, `diff` or `list` |
| `of` | Instead of `fields`, when each entry is one value |
| `for` | For a map: one entry for each thing in this list, by its id, and no others |
| `info` | On a field: what it is. The model is told this |
| `from`, `until` | On an `integer` or `number`: the lowest and highest |

A field the panel uses that isn't in the type is an error. So is giving the input data without those fields.

You can also write the type out under `response_format`, when no template has it.

It's sent as a JSON Schema in the API's own `response_format` field, next to `messages`. Not every model
takes that. For one that doesn't, set `format_by: message` on the connector, and it's added in words to
your last message.

#### Showing it the panel

`${templates.contributions.panel}` in `system` or a message puts in the template's panel, exactly as it's
written in the file. The model can then see that `focus` is a subtitle, and what each meter label is.
`${templates.contributions.inputs.summary}` in text puts in the type.

Either way, the reply is checked against it, and sent back with what's wrong if it doesn't fit.

| When | What happens |
|---|---|
| The service is busy or down | Asks again, up to `tries` |
| The key is wrong | Fails at once |
| There's too much to send | Fails and says how much. Nothing is cut quietly |
| The reply is cut off | Fails, and says to raise `max_tokens` |

`python3 check.py design1.yml --id m1 --due 2027-03-12 --input summary` prints what would be sent, before the line about form.

### Pipes

Data can use other data in its `fetch`, so one step feeds the next:

```text
repos, git-emails → work.commits, work.changes → summary
                         └──────────────────────→ questions
```

```yaml
summary:
  fetch:
    connector: summarizer
    get: reply
    using: [team.members, work.commits, work.changes]
```

One run can get several things. With a list, the result has a part for each:

```yaml
work:
  fetch:
    connector: team-repos
    get: [commits, changes]
    options:
      since: ${this_milestone.work_from}
```

Use the parts by name: `show: work.commits`, or `using: [work.commits]`. They share `per`, `read` and
`refresh`. With a single name instead of a list, the data is that one thing, with no parts.

Options can go in two places. On the connector, they apply to everything it gets, such as which
repositories. On the fetch, they apply to that run, such as how far back to look.

Pedagog works out the order from `using` and any `${…}`, which
`python3 check.py design1.yml --flow` prints.

- **When something changes,** whatever was made from it is fetched again, then redrawn.
- **If the input is the same as last time,** the fetch is skipped.
- **If one step fails,** it keeps its last good value, and the steps after it wait. The rest still draws.
- **Going in a circle** is an error.
- **Students can't see** anything made from data they can't read, whatever a panel says.
- **Secrets** go to the connector, never into the data.

## Sharing between courses

`include` brings in another file. That file can have anything except `panels`, since those show on
screen. To share a panel, make it a template with `panel`:

```yaml
# shared.yml
templates:
  meetings:
    inputs:
      also_due:                # only a type: a course has to give it
        type: checklist
      notes:                   # has data: already specified
        type: text
        data: meeting-notes
    panel:
      title: Meetings
      sections:
        - title: Also due
          show: ${also_due}
        - title: Meeting notes
          show: ${notes}
```

Then use it in the course's own file:

```yaml
# design1.yml
include: shared.yml
panels:
  layout:
    - [meetings]
  meetings:
    use: meetings
    with:
      also_due: other-dates    # required
      notes: sponsor-notes     # optional, instead of meeting-notes
```

| An input's `type` | You give | Already specified with |
|---|---|---|
| `tasks`, `text`, `checklist`, `files`, `list`, `map` | the name of some data of that type | `data` |
| `string`, `number`, `bool`, `date`, `url` | a value, or `${…}` that makes one | `value` |

- **Not listed, not shown.** A panel that's listed but isn't in `layout` goes under "Additional".
- **Only inputs can be given.** You can also change `title` and `release` next to `use`.
- **A template can have its own `data`.** It only exists, and is only fetched, if the template is used.
- **Templates of checks or sections** have inputs too, but only values.

## When something goes wrong

| When | What happens |
|---|---|
| Uploading a config that uses an undeclared name, field, test or input | The upload fails and says where |
| Uploading a config with a panel that can't be drawn | The upload fails. Every panel is drawn for staff and students, with and without data |
| A fetch fails when a team submits | The submission counts. Staff see a warning on it, and the last good value stays |
| A fetch fails and there's no earlier value | Only what needs it is blank |
| A file in `paths` isn't in the submission | The panel says so, and staff see a warning |

Students only hear about problems they can fix, such as a missing file. They never see a connector's error text.

Run the upload checks yourself with `python3 check.py design1.yml`. It tries the panels
on made-up assignments, due around every date in your constants. To see one drawn, say which:
`python3 check.py design1.yml --id m1 --due 2027-03-12`.
