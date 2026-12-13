# Members and names (web UI step 6)

Step 6 of [the web UI plan](2026-10-20-web-ui-implementation.md): people get given, family and preferred names, and the course's Members page joins the web UI.

## Rationale

- **Names:** a user has one `name` string today. The results table and the export sort it as a whole, and emails can't greet by first name. The web UI plan chose given, family and preferred names: shown as preferred-or-given then family, sorted by family then given.
- **Members:** staff manage the roster only through `hammer` today. The api already lists, adds, changes, drops and imports (with a dry run). The web UI has no Members page.

## What changes

### Names

- **Store (migration 0022):**
  - `users` gains `given_name`, `family_name` and `preferred_name` (all optional);
  - existing names split on the last space (one word: given only);
  - `name` stays, read-only, until the next release, so a wrong split can be fixed by hand.
- **Core:** one place for each rule, used by the api, the export and the web:
  - `display_name` (preferred-or-given, then family; the email when all are empty);
  - `sort_key` (family, then given, then email);
  - `greeting` (preferred-or-given, for emails in step 11).
- **Api:**
  - `UserView`, member rows and results rows carry `given`, `family`, `preferred` and the computed `name`;
  - the results list sorts by `sort_key`; the export gains `family_name` and `given_name` columns (from the results plan's "room for step 6");
  - `PUT /api/me/name { preferred }`: only you set your preferred name;
  - `PUT …/members/{email}` accepts `given` and `family` (instructors and admins);
  - imports set given and family only, never preferred. An `email,name` CSV splits on the last space; Canvas's "Last, First" splits on the comma.
- **`hammer`:** `members add … --given --family`, `members name <email> --given --family`, `me name --preferred`.

### The Members page (`/courses/:c/members`)

- **List:** in the Results tab's style:
  - rows: name, email, role chip, and badges for source and dropped;
  - toolbar: fuzzy search (the same matcher), a role filter, and the eye for dropped members;
  - 50 rows at a time.
- **A peek per member:**
  - who added them and when;
  - for instructors: change role, edit given and family names, drop or restore;
  - graders see it read-only and may drop only themselves.
- **Popups (instructors):**
  - **Add people:** emails, one per line or comma-separated; role; optional given and family names. It shows a result per email: added / restored / role changed (from → to) / already a member.
  - **Import roster:** a CSV file (`email,name`, or Canvas's gradebook export).
    - **Preview** (the dry run): how many are listed, would add, would restore, already members, staff left alone, who'd be dropped with "also drop students not in the file", and skipped rows with why.
    - **Import:** shows the same counts as done.
  - **Guard rails as the api returns them:** "the last instructor" can't be removed; only an admin can remove or demote another instructor.
- **"Your name…":** in the user menu. It shows the given and family names (read-only) and sets the preferred name.
- **Nav:** Members in the course nav for staff.

## Alternatives considered

- **Keep one name field and parse it when sorting:** no migration, but "Last, First" and multi-word family names sort wrong, and emails can't greet by first name.
- **A plain table for Members:** simpler, but the Results tab's list, peek and toolbar already exist, and staff learn one pattern.

## Decisions

- **Bundle budget:** raised to 1 MB, warn-only (#105). Splitting a student build from a staff build is due before the beta.
- **The old `name` column:** kept read-only for one release, then a migration drops it.

## Rollback

- **Migration 0022:** its down migration drops the three columns; `name` was never changed.
- **Code:** each PR reverts on its own. The web page goes; the api returns `name` only again.

## Steps (PRs)

1. **Names** (`feat/names`): migration 0022, the core rules, the api fields and endpoints, the results sort and the export columns, `hammer`.
   - **Tests:**
     - store: the split, including one-word names;
     - core: display, sort and greeting;
     - api: only you set your preferred name; graders can't edit names; imports never touch preferred; "Last, First" splits.
2. **Members page** (`feat/web-members`): the page, its peek and popups, "Your name…", the nav item.
   - **Tests:**
     - browser: search and filters, the import preview's counts, guard-rail refusals shown in place;
     - kind e2e: import a CSV in the browser (preview, then import), then drop and restore one student.
