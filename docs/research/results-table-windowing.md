# Rendering the staff results table: all rows, browser paging, or windowing

Research for issue #80 (map #78, web UI step 5). Question: in the Leptos 0.8 CSR web app,
should the staff results table (about 640 students, up to a few thousand; 9 cells per row)
render every row, page in the browser, or render only the visible rows? Does 640 need any of it?

Date: 2026-12-11. Leptos 0.8.22 / tachys 0.2.19 / reactive_graph 0.2.16 (from `Cargo.lock`).

## Answer

- **640 rows does not need windowing.** Measured here, a keyed `<For>` table of 640 rows shaped like
  the results table mounts and lays out in about 40 ms and re-sorts in about 35 ms on the test
  machine, well inside the 200 ms "good" responsiveness threshold.
- **Rendering everything stops being acceptable at roughly 1,000 to 1,500 rows on an ordinary
  laptop** (inferred: measured numbers below, scaled for a slower machine). At 2,000 rows a re-sort
  takes about 110 ms on a fast machine; at 5,000 about 300 ms and the first render about 450 ms.
- **CSS `content-visibility: auto` does not help a `<table>`:** the spec makes it a no-op on table rows
  and row groups, and the measurement showed no gain.
- **Ranked for this project** (smallest bundle, no new dependency first):
  1. **Page 50 rows in the browser** (the canvas's design). Cost stays flat at any class size
     (about 10 ms per page change), about 40 lines of code, no dependency. Costs: Ctrl/Cmd-F and
     printing only see the current page; sort and search must reset to page 1.
  2. **Render every row.** The least code, and find-in-page, printing and Tab order all just work.
     Fine at 640, but cost grows with the class, so it suits a supported class size capped near 1,000.
  3. **Hand-written windowing.** One scrolling list at any size, but about 100 to 150 lines plus tests,
     a fixed row height, `table-layout: fixed`, and find-in-page, printing and Tab break past the
     rendered rows. Worth it only if one unpaged list of thousands is a requirement.
  4. **A crate** (`leptos-struct-table` is the only maintained Leptos 0.8 option). It needs approval and
     replaces the hand-styled `.dt` table with a table framework. The bundle cost was not measured.
  5. **`content-visibility: auto`.** Rejected: it does nothing on table rows.
- **Flag for the plan:** `docs/plans/2026-10-20-web-ui-implementation.md` says "only visible rows
  rendered (windowing)", and the canvas draws paging. Whichever option is chosen, that line needs
  updating.

## Comparison

| | Render all | Page 50 (canvas) | Hand-written windowing | `content-visibility` on rows |
|---|---|---|---|---|
| New dependency | none | none | none (may need a `web-sys` feature) | none |
| Code (rough) | smallest | +~40 lines | +~100–150 lines | 1 CSS rule |
| Cost grows with class size | yes (linear) | no | no | n/a |
| 640 rows: first render / re-sort | ~40 ms / ~35 ms | ~4 ms / ~5 ms | ~like paging (inferred) | no gain |
| 5,000 rows: first render / re-sort | ~400 ms / ~300 ms | ~4 ms / ~5 ms | ~like paging (inferred) | no gain |
| Ctrl/Cmd-F finds any student | yes | current page only | rendered rows only | n/a |
| Print the whole table | yes | current page only | rendered rows only | n/a |
| Tab through every row | yes | per page | breaks at the rendered edge | n/a |
| Column widths stable | yes | can shift per page (auto layout) | needs `table-layout: fixed` | n/a |

## What was measured (verified)

A throwaway `wasm_bindgen_test` under `crates/web` (deleted afterwards, never committed) mounted
a `<table class="dt">` with the real `pedagog.css` injected, a 9-column header, and a keyed `<For>`
over N rows. Each row had a name link, email, counted submission, late, status, and four score cells
with two lines ("30 / 45" over "9 / 12 tests"), plus one reactive class per row (`is-selected`).
Times come from `performance.now()`:

- **mount (dom):** building the view synchronously. **+layout:** then forcing layout
  (`offsetHeight`). **+frame:** then the next animation frame plus a task (roughly painted).
- **Updates** (re-sort, filter, clear filter): time from `set` until the DOM shows the expected first
  row, then forced layout. This includes one `setTimeout(0)` wait, so a few ms of each is timer overhead.

Setup: headless Chrome 159 via `cargo test -p pedagog-web --target wasm32-unknown-unknown`,
on an Apple M5 (10 cores, 16 GB). The numbers below use the production `web` profile (opt-level z,
LTO, `--cfg erase_components`). Each figure is the median of 3 runs after a warm-up (range in brackets).
All values are ms.

| N rows | mount (dom) | +layout | +frame | re-sort by name | re-sort by score | search keeps 1/3 | clear search |
|---|---|---|---|---|---|---|---|
| 640 | 16.5 [16–23] | 38.7 [36–58] | 45.2 [45–65] | 36.3 [29–42] | 33.6 [34–37] | 15.9 [15–16] | 39.7 [36–43] |
| 2,000 | 51.4 [47–53] | 114 [114–157] | 138 [133–176] | 111 [108–115] | 114 [111–129] | 48 [43–51] | 131 [128–151] |
| 5,000 | 147 [147–180] | 399 [381–501] | 467 [440–589] | 319 [307–356] | 280 [276–291] | 125 [121–165] | 485 [373–742] |
| 50 (one page of 640) | 1.2 | 3.6 | 10.4 | next page 9.2, sort then page 1 5.6 | | | |

Other measured results:

- **Sorting the `Vec` itself is negligible:** 0.1 ms at 640 rows, about 1 ms at 5,000. The cost is the
  DOM moves and relayout. Re-sort time grows about linearly with N (36, 111, 319 ms).
- **Per-row subscriptions to a shared signal cost O(n) per change.** Changing the selected row, with
  each row's class closure reading one `selected` signal, took 2 ms at 640 rows, about 20 ms at 2,000
  and 66 to 99 ms at 5,000. A debug build took 1.6 s at 5,000. With `reactive_graph`'s `Selector`
  it stayed about 2 ms at every size. If the table renders all rows, any per-row reactive state
  should use `Selector` or avoid shared signals.
- **`content-visibility: auto` on `tbody tr` or on `tbody`** (with `contain-intrinsic-size`) gave no
  consistent change. 2,000 rows, +layout: plain 127 to 302 ms, rows 127 ms, tbody 135 ms. 5,000 rows:
  plain 312 ms, rows 375 ms, tbody 532 ms. This matches the spec (below).
- **Wasm memory** grew by about 3 to 3.5 MB per 640-row mount, about 10 MB per 2,000 and 25 to 30 MB per
  5,000. The test leaked each mount on purpose, so this is an upper bound per mount. It includes the
  row data's clones. Wasm linear memory does not shrink.
- A debug build (the default `cargo xtask web-test`) was about 1.5 to 2.5 times slower to mount at
  the same sizes.

Not measured: a slower "ordinary laptop", Firefox, Safari, real paint time (headless), and the
bundle-size cost of each option.

## Findings by option

### 1. Render everything

- **Leptos `<For>` is a keyed list.** With stable keys "the framework does not need to rerender any of
  the items" and it can "very efficiently add, remove, and move items"
  ([Leptos book, Iteration](https://book.leptos.dev/view/04_iteration.html)).
- **How it moves rows:** tachys's keyed rebuild diffs old and new key sets by position into remove, move
  and add operations, groups adjacent moves, and reuses existing DOM for kept keys
  (`tachys-0.2.19/src/view/keyed.rs`, `diff` and `apply_diff`;
  [source](https://github.com/leptos-rs/leptos/blob/main/tachys/src/view/keyed.rs)).
  `get_next_closest_mounted_sibling` scans forward linearly (`keyed.rs:512`), so heavy reorders
  could be superlinear in theory. The measured re-sorts were close to linear up to 5,000.
- **Clearing a search re-creates the removed rows** (new keys call the row's view function). That is
  why "clear search" costs about as much as a mount of the restored rows.
- **Leptos ships no virtualization or windowing component.** None of `leptos-0.8.22`, `tachys-0.2.19`
  or `reactive_graph-0.2.16` mentions virtualization (searched locally), and the book doesn't cover it.
- **DOM size:** 640 rows × (1 `tr` + 9 `td` + about 9 inner elements and text) is about 12,000 elements,
  far past Lighthouse's DOM-size warning (about 800 body nodes) and error (about 1,400). That audit is a
  general heuristic about style-calculation and memory cost; it recommends windowing for long lists
  ([Chrome docs, Avoid an excessive DOM size](https://developer.chrome.com/docs/lighthouse/performance/dom-size)).
  The measured times are the better guide here.
- **Responsiveness target:** INP "below or at 200 milliseconds" is good, 200 to 500 ms needs
  improvement, and above 500 ms is poor. It is measured from input to the next paint
  ([web.dev, INP](https://web.dev/articles/inp)).
- **Where it stops being fine (inferred):** on the M5, 640 rows is far inside the 200 ms "good" range
  (re-sort about 35 ms, first paint about 45 ms). 2,000 rows (re-sort about 110 ms, clear search about
  130 ms) is still "good" there. An ordinary laptop is plausibly 2 to 4 times slower single-threaded
  (an assumption, not measured). That puts 2,000 rows at roughly 220 to 520 ms, in "needs
  improvement", and 5,000 rows at 0.6 to 1.9 s, "poor". So rendering everything is fine up to about
  1,000 rows and degrades past about 1,500.
- **Wins:** find-in-page, printing, Tab order and screen-reader row counts all work with no extra work.

### 2. Page 50 in the browser (the canvas's design)

- **Measured flat cost:** mount a page in about 4 ms with layout; next page about 9 ms; sort then show
  page 1 about 6 ms, regardless of class size. Sorting and filtering the full `Vec` in a `Memo` costs
  about 1 ms at 5,000.
- **Code:** a `page` signal (or query parameter), a `Memo` of the sorted and filtered rows, a slice
  `[page*50 .. min(len, page*50+50)]` fed to the keyed `<For>`, the "1–50 of 431" text and
  Previous/Next buttons styled by the existing `.pager`. Roughly 40 lines plus a browser test.
  No dependency and no new `web-sys` feature.
- **Sort and search:** changing either should reset to page 1, or the page can be clamped when the
  filtered list shrinks. Otherwise "page 7 of 2" appears. The plan keeps filters and search in the
  query string, so the page number can live there too (back and forward restore it).
- **Find-in-page:** Ctrl/Cmd-F searches only the DOM, so students on other pages are not found. The
  table's own search box must be the way to find a student. That is a UX cost to state in the plan,
  and it is the same for windowing.
- **Keyboard and screen readers:** Tab order is natural within a page, and Previous/Next are ordinary
  buttons. The row count a screen reader announces is the page's 50 unless the table sets
  `aria-rowcount` to the total and `aria-rowindex` on rows. That is optional for paging, since the
  pager text already says "of 431" ([MDN, aria-rowcount](https://developer.mozilla.org/en-US/docs/Web/Accessibility/ARIA/Reference/Attributes/aria-rowcount)).
- **Column widths** under the default automatic table layout come from the rendered cells, so they can
  shift between pages ([CSS 2.1 §17.5.2, table width algorithms](https://www.w3.org/TR/CSS21/tables.html#width-layout)).
  Fixed column widths or `table-layout: fixed` avoid this. This is cosmetic.
- **Printing** prints the current page only. A CSV export (also in scope for #78) covers "the whole
  class on paper".

### 3. Hand-written windowing

- **Mechanics in Leptos 0.8:**
  - a fixed row height `H`, enforced in CSS (`height` on `tr`, `white-space: nowrap` and ellipsis in
    cells; the two-line score cells make `H` about 53 px with `.dt td` padding);
  - a scroll listener (`window_event_listener(ev::scroll, …)` for page scroll, or `on:scroll` on a
    scrolling wrapper) and a resize listener, updating `first = (scrollY - tableTop)/H - overscan` and
    `count = viewportHeight/H + 2*overscan`;
  - a top spacer `<tr aria-hidden="true" style="height: {first*H}px">`, a keyed `<For>` over the visible
    slice, and a bottom spacer for the rest.
- **Table specifics:**
  - The automatic table layout sizes columns from the rendered rows only, so widths would jump while
    scrolling. It needs `table-layout: fixed` with explicit column widths
    ([CSS 2.1 §17.5.2](https://www.w3.org/TR/CSS21/tables.html#width-layout)).
  - The existing sticky `th` (`.dt th { position: sticky; top: 0 }`) keeps working, since sticky
    offsets against the nearest scrolling ancestor, "including table-related elements"
    ([MDN, position](https://developer.mozilla.org/en-US/docs/Web/CSS/position)).
  - On narrow screens a wrapped name breaks the fixed height.
- **Accessibility:** the table must set `aria-rowcount` to the total and `aria-rowindex` on each
  rendered row, or screen readers announce only the rendered rows
  ([MDN, aria-rowcount](https://developer.mozilla.org/en-US/docs/Web/Accessibility/ARIA/Reference/Attributes/aria-rowcount)).
- **Find-in-page, Tab and print:** only rendered rows are in the DOM, so Ctrl/Cmd-F misses the rest.
  Tabbing past the last rendered row jumps out of the table, and printing shows only a window (inferred
  from the DOM model; not tested).
- **Code:** roughly 100 to 150 lines plus browser tests (scroll position to visible slice, spacer
  heights). Small in bundle terms, but the most code and the most edge cases of the no-dependency
  options. Measuring the table's top may need the `DomRect` `web-sys` feature
  (`getBoundingClientRect`); `offsetTop` works without it. A feature is not a new crate, but it is a
  manifest change.
- **Per-frame cost** is about that of one page change (about 4 to 9 ms for 50 rows measured), so it
  stays smooth at any class size.

### 4. CSS `content-visibility: auto`

- **What it does:** it turns on layout, style and paint containment and skips rendering an off-screen
  element's contents. That saves style, layout and paint, not DOM creation or the wasm work of building
  the rows ([MDN, content-visibility](https://developer.mozilla.org/en-US/docs/Web/CSS/content-visibility);
  [web.dev, content-visibility](https://web.dev/articles/content-visibility)). Here DOM building is 40%
  of the mount (16 of 39 ms at 640 rows), and re-sorts are mostly DOM moves.
- **It does not apply to table rows.** The property applies to "elements for which size containment can
  apply". Size containment "has no effect" if the principal box "is an internal table box". Layout and
  paint containment have no effect on "an internal table box other than table-cell"
  ([CSS Containment Level 2, §3.1, §3.3, §3.5, §4](https://drafts.csswg.org/css-contain-2/)). `tr`
  (table-row) and `tbody` (table-row-group) are internal table boxes, so `content-visibility: auto` on
  them does nothing. The measurement agreed. Using it would mean giving up `<table>` layout for
  `display: block` rows or a CSS grid.
- **Find-in-page and accessibility (where it does apply):** skipped contents "must still be available
  as normal to user-agent features such as find-in-page, tab order navigation" and stay in the
  accessibility tree ([CSS Contain 2, `#using-cv-auto`](https://drafts.csswg.org/css-contain-2/);
  [MDN](https://developer.mozilla.org/en-US/docs/Web/CSS/content-visibility)).
- **Support** ([MDN browser-compat-data](https://github.com/mdn/browser-compat-data/blob/main/css/properties/content-visibility.json)):

  | Browser | `content-visibility` (incl. `auto`) |
  |---|---|
  | Chrome and Edge | 85 |
  | Firefox | 125 |
  | Safari and iOS Safari | `auto` is partial from 18 to 25 ("Skipped content is not findable via find-in-page"); full from 26 |

  For `contain-intrinsic-size`: Chrome 83, Firefox 107, Safari 17. Its `auto` keyword arrived in
  Chrome 117, Firefox 117 and Safari 17
  ([BCD](https://github.com/mdn/browser-compat-data/blob/main/css/properties/contain-intrinsic-size.json)).
  The plan's "last two versions" of each browser covers all of these. That is moot, given the table
  rule above.

### 5. Existing crates (would need approval)

Data from the crates.io API on 2026-12-11.

| Crate | Latest | Leptos | Maintenance | Notes |
|---|---|---|---|---|
| [`leptos-struct-table`](https://github.com/Synphonyte/leptos-struct-table) | 0.20.0 (2026-11-19) | `^0.8` | active, about 40k recent downloads, releases every few months | A whole table framework: derive-based columns, sorting, `DisplayStrategy::{Virtualization, InfiniteScroll, Pagination}`. "Only visible rows (plus some extra) will be displayed" ([docs](https://docs.rs/leptos-struct-table/0.20.0/leptos_struct_table/enum.DisplayStrategy.html), [README](https://docs.rs/crate/leptos-struct-table/0.20.0/source/README.md)). Pulls in `leptos-use-*` subcrates (element-size, scroll, event-listener, debounce). The README doesn't state the bundle size. It would replace the hand-styled `.dt` markup with its renderers. |
| [`leptos-use`](https://github.com/Synphonyte/leptos-use) | 0.20.0 (2026-10-20) | `^0.8` | very active | No virtual-list function among its 0.20 features (it has scroll, element-size, intersection-observer and infinite-scroll). Those would only be building blocks for hand-written windowing, which `web-sys` already covers. |
| [`leptos_virtual_scroller`](https://github.com/Ovenoboyo/leptos_virtual_scroller) | 0.1.1 (2025-12-25) | `^0.8.11` | one release, 0 stars, about 95 recent downloads | `VirtualScroller` with a fixed `item_height`. Depends on `leptos-use ^0.16` (a second, older `leptos-use`). Table support is not documented. |
| `leptos-windowing` / `leptos-pagination` | 0.3.0 (2026-01-13) | `^0.8` | low use (about 56 and 16 recent downloads) | Depend on `leptos-use ^0.18` and `reactive_stores`. Not examined further. |

Bundle cost was not measured for any crate. The budget headroom is about 26 KB gzipped (494 of
520 KB). Any of these pulls in at least several `leptos-use` subcrates, and `leptos_virtual_scroller`
would duplicate an older `leptos-use`.

## Verified vs inferred

- **Verified (measured here):**
  - all timings and memory figures above (headless Chrome 159, Apple M5, `web` profile);
  - that `content-visibility` on `tr` or `tbody` gave no gain;
  - the `Selector` result.
- **Verified (read from primary sources):**
  - the spec rules for containment on internal table boxes;
  - `content-visibility` find-in-page and accessibility behaviour, and browser versions (BCD);
  - INP thresholds; the Lighthouse DOM thresholds; `aria-rowcount`;
  - `<For>` behaviour and tachys's keyed diff (local source);
  - that Leptos has no windowing component; crate versions and dependencies (crates.io).
- **Inferred:**
  - that an ordinary laptop is 2 to 4 times slower than an M5, and so the 1,000 to 1,500 row threshold;
  - windowing's per-frame cost (taken from the page-change measurement);
  - windowing's code size and its find-in-page, Tab and print behaviour;
  - paging's code size;
  - crates' bundle impact.
