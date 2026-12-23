//! A running phase's log, line by line as it's written (`…/log?phase=&follow`),
//! kept scrolled to its end unless the reader scrolled up. A dropped stream is
//! opened again after a moment, and starts over from the first line.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use leptos::prelude::*;
use serde::Deserialize;

use crate::components::ansi::{self, Span};

/// Past this many lines, the earliest are dropped from the page (counted).
pub const MOST_LINES: usize = 20_000;
/// Within this many pixels of the end counts as at the end.
const NEAR_END_PX: f64 = 24.0;
const RECONNECT_SECS: f64 = 2.0;

/// What has arrived so far.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Followed {
    /// The lines shown, in the batches they came in, each line ending in a
    /// newline.
    pub batches: VecDeque<Batch>,
    pub lines: usize,
    /// Lines dropped from the start to keep the page light.
    pub earlier: usize,
    /// The phase ended (or wasn't running).
    pub over: bool,
    /// Colours carry on from one line to the next.
    colours: ansi::Parser,
}

/// Lines that came together, drawn once.
#[derive(Clone, Debug, PartialEq)]
pub struct Batch {
    /// Unique for the page's life: the same key is the same drawing.
    pub key: u64,
    pub spans: Arc<[Span]>,
    lines: usize,
}

static NEXT_KEY: AtomicU64 = AtomicU64::new(0);

fn next_key() -> u64 {
    NEXT_KEY.fetch_add(1, Ordering::Relaxed)
}

impl Followed {
    pub fn add(&mut self, lines: &[String]) {
        if lines.is_empty() {
            return;
        }
        let mut spans = Vec::new();
        for l in lines {
            self.colours.feed(l, &mut spans);
            self.colours.feed("\n", &mut spans);
        }
        self.batches.push_back(Batch {
            key: next_key(),
            spans: spans.into(),
            lines: lines.len(),
        });
        self.lines += lines.len();
        let mut extra = self.lines.saturating_sub(MOST_LINES);
        self.lines -= extra;
        self.earlier += extra;
        while extra > 0
            && let Some(first) = self.batches.front_mut()
        {
            if first.lines <= extra {
                extra -= first.lines;
                self.batches.pop_front();
            } else {
                first.spans = ansi::drop_lines(&first.spans, extra).into();
                first.lines -= extra;
                first.key = next_key();
                extra = 0;
            }
        }
    }

    /// The lines shown, without their colours.
    #[cfg(test)]
    pub fn text(&self) -> String {
        self.batches.iter().map(|b| ansi::plain(&b.spans)).collect()
    }
}

#[derive(Deserialize)]
struct LinesEvent {
    lines: Vec<String>,
}

/// A `lines` event's lines.
pub fn parse_lines(data: &str) -> Vec<String> {
    serde_json::from_str::<LinesEvent>(data)
        .map(|e| e.lines)
        .unwrap_or_default()
}

/// Whether a scrolled box shows its end.
pub fn at_end(scroll_top: f64, scroll_height: f64, client_height: f64) -> bool {
    scroll_height - scroll_top - client_height <= NEAR_END_PX
}

/// Follow `path` (a log's api path with its phase, without `&follow`) into
/// `followed` until the phase ends or the calling component goes away.
pub fn follow(path: &str, followed: RwSignal<Followed>) {
    let url = crate::api::url(&format!("{path}&follow"));
    // The stream open now; disposed with the calling component.
    let open = StoredValue::new_local(None::<gloo_net::eventsource::futures::EventSource>);
    let close = move || {
        open.try_update_value(|o| {
            if let Some(s) = o.take() {
                s.close();
            }
        })
    };
    on_cleanup(move || {
        close();
    });
    leptos::task::spawn_local(async move {
        use futures::StreamExt;
        loop {
            let Ok(mut source) = gloo_net::eventsource::futures::EventSource::new(&url) else {
                break;
            };
            let streams: Vec<_> = ["lines", "end"]
                .into_iter()
                .filter_map(|name| source.subscribe(name).ok())
                .collect();
            if let Some(Some(source)) = open.try_set_value(Some(source)) {
                // The component is gone already.
                source.close();
                break;
            }
            let mut all = futures::stream::select_all(streams);
            let mut fresh = true;
            let mut ended = false;
            while let Some(Ok((name, message))) = all.next().await {
                if fresh {
                    // A stream starts from the first line.
                    followed.try_set(Followed::default());
                    fresh = false;
                }
                if name == "end" {
                    ended = true;
                    break;
                }
                let data = message.data().as_string().unwrap_or_default();
                followed.try_update(|f| f.add(&parse_lines(&data)));
            }
            // Closed before the browser reconnects by itself (it would start over).
            if close().is_none() {
                break;
            }
            if ended {
                followed.try_update(|f| f.over = true);
                break;
            }
            crate::events::sleep(RECONNECT_SECS).await;
        }
    });
}

/// The lines in a code box that keeps to its end while the reader is there.
#[component]
pub fn LogLines(followed: RwSignal<Followed>) -> impl IntoView {
    let pre = NodeRef::<leptos::html::Pre>::new();
    let stick = RwSignal::new(true);
    let to_end = move || {
        if let Some(p) = pre.get_untracked() {
            p.set_scroll_top(p.scroll_height());
        }
    };
    Effect::new(move || {
        followed.track();
        if stick.get_untracked() {
            request_animation_frame(to_end);
        }
    });
    let on_scroll = move |_| {
        if let Some(p) = pre.get_untracked() {
            stick.set(at_end(
                f64::from(p.scroll_top()),
                f64::from(p.scroll_height()),
                f64::from(p.client_height()),
            ));
        }
    };
    view! {
        <div class="codewrap">
            <pre class="code" style="max-height: 480px; overflow: auto" node_ref=pre on:scroll=on_scroll aria-live="off">
                {move || followed.with(|f| (f.earlier > 0).then(|| view! { <span class="dim">{format!("… {} earlier lines\n", f.earlier)}</span> }))}
                <For
                    each=move || followed.with(|f| f.batches.iter().map(|b| (b.key, b.spans.clone())).collect::<Vec<_>>())
                    key=|(key, _)| *key
                    children=|(_, spans)| ansi::styled(&spans)
                />
            </pre>
        </div>
        <div class="code-foot">
            <span>{move || followed.with(|f| {
                let n = f.lines + f.earlier;
                let lines = if n == 1 { "1 line".to_owned() } else { format!("{n} lines") };
                if f.over { lines } else { format!("{lines} so far · live") }
            })}</span>
            {move || (!stick.get()).then(|| view! {
                <button class="btn-link" type="button" on:click=move |_| { stick.set(true); to_end(); }>"Jump to the end"</button>
            })}
        </div>
    }
}

/// A running phase's log, followed live.
#[component]
pub fn LiveLog(path: String) -> impl IntoView {
    let followed = RwSignal::new(Followed::default());
    follow(&path, followed);
    view! {
        {move || (followed.with(|f| f.lines + f.earlier == 0 && !f.over)).then(|| view! {
            <p class="small muted">"Waiting for the first lines…"</p>
        })}
        <LogLines followed=followed/>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|l| (*l).to_owned()).collect()
    }

    #[test]
    fn lines_are_added_and_the_earliest_dropped_past_the_most() {
        let mut f = Followed::default();
        f.add(&strings(&["Step 1/3", "Step 2/3"]));
        assert_eq!(f.text(), "Step 1/3\nStep 2/3\n");
        assert_eq!((f.lines, f.earlier), (2, 0));

        let mut f = Followed::default();
        let many: Vec<String> = (0..MOST_LINES + 3).map(|i| i.to_string()).collect();
        f.add(&many);
        assert_eq!((f.lines, f.earlier), (MOST_LINES, 3));
        let text = f.text();
        assert!(text.starts_with("3\n4\n"), "{}", &text[..10]);
        assert!(text.ends_with(&format!("{}\n", MOST_LINES + 2)));
    }

    #[test]
    fn colours_carry_across_lines_and_batches() {
        let mut f = Followed::default();
        f.add(&strings(&[
            "\x1b[36mINFO\x1b[0m[0001] Retrieving image",
            "\x1b[33mwarn",
        ]));
        f.add(&strings(&["still yellow\x1b[0m", "plain"]));
        assert_eq!(
            f.text(),
            "INFO[0001] Retrieving image\nwarn\nstill yellow\nplain\n"
        );
        let second = &f.batches[1].spans;
        assert_eq!(second[0].text, "still yellow");
        assert_eq!(second[0].style, f.batches[0].spans[2].style);
        assert_eq!(second[1].text, "\nplain\n");
    }

    #[test]
    fn dropping_lines_redraws_only_the_batch_cut_into() {
        let mut f = Followed::default();
        f.add(&strings(&["a", "b"]));
        f.add(
            &(0..MOST_LINES - 3)
                .map(|i| i.to_string())
                .collect::<Vec<_>>(),
        );
        let keys: Vec<u64> = f.batches.iter().map(|b| b.key).collect();
        f.add(&strings(&["x", "y"]));
        assert_eq!((f.lines, f.earlier), (MOST_LINES, 1));
        assert_ne!(f.batches[0].key, keys[0], "a new key: drawn again");
        assert_eq!(f.batches[1].key, keys[1], "kept as drawn");
        assert!(f.text().starts_with("b\n0\n"));

        f.add(&strings(&["z"]));
        assert_eq!(f.batches.len(), 3, "the first batch went whole");
        assert!(f.text().starts_with("0\n"));
    }

    #[test]
    fn a_lines_event_parses() {
        assert_eq!(
            parse_lines(r#"{"lines": ["a", "b\rc"]}"#),
            strings(&["a", "b\rc"])
        );
        assert!(parse_lines("nonsense").is_empty());
    }

    #[test]
    fn near_the_end_counts_as_the_end() {
        assert!(at_end(520.0, 1000.0, 480.0));
        assert!(at_end(500.0, 1000.0, 480.0));
        assert!(!at_end(0.0, 1000.0, 480.0));
        assert!(at_end(0.0, 100.0, 480.0), "short enough to show it all");
    }
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod browser {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    use super::*;
    use crate::testing::{mount, settle, text, until};

    wasm_bindgen_test_configure!(run_in_browser);

    fn pre(root: &web_sys::HtmlElement) -> web_sys::Element {
        root.query_selector("pre.code").unwrap().unwrap()
    }

    #[wasm_bindgen_test]
    async fn colours_show_without_their_codes() {
        let followed = RwSignal::new(Followed::default());
        let root = mount(move || view! { <LogLines followed=followed/> });
        followed.update(|f| {
            f.add(&[
                "\x1b[36mINFO\x1b[0m[0001] Retrieving image".to_owned(),
                "\x1b[31mERRO\x1b[0m[0002] \x1b]8;;https://x.org\x1b\\x\x1b]8;;\x1b\\".to_owned(),
            ])
        });
        let shown = "INFO[0001] Retrieving image\nERRO[0002] x\n";
        until("the coloured lines", || text(&root, "pre.code") == shown).await;
        assert_eq!(text(&root, "pre.code"), shown);
        let classes: Vec<String> = crate::testing::all(&root, "pre.code span")
            .iter()
            .map(|s| s.class_name())
            .collect();
        assert_eq!(classes, ["a-fg6", "a-fg1"]);

        // A new batch draws only itself.
        let first = crate::testing::all(&root, "pre.code span").remove(0);
        followed.update(|f| f.add(&["\x1b[1;32mdone\x1b[0m".to_owned()]));
        until("the next batch", || {
            text(&root, "pre.code").ends_with("done\n")
        })
        .await;
        let now = crate::testing::all(&root, "pre.code span");
        assert!(now[0].is_same_node(Some(&first)), "kept as drawn");
        assert_eq!(now[2].class_name(), "a-fg2 a-b");
    }

    #[wasm_bindgen_test]
    async fn lines_appear_as_they_arrive_and_keep_to_the_end() {
        let followed = RwSignal::new(Followed::default());
        let root = mount(move || view! { <LogLines followed=followed/> });
        followed.update(|f| f.add(&["INFO Unpacking rootfs".to_owned()]));
        until("the line", || {
            text(&root, "pre.code") == "INFO Unpacking rootfs\n"
        })
        .await;
        assert_eq!(text(&root, "pre.code"), "INFO Unpacking rootfs\n");
        assert_eq!(text(&root, ".code-foot"), "1 line so far · live");

        let many: Vec<String> = (0..200).map(|i| format!("Step {i}")).collect();
        followed.update(|f| f.add(&many));
        let p = pre(&root);
        let kept_at_end = || {
            at_end(
                f64::from(p.scroll_top()),
                f64::from(p.scroll_height()),
                f64::from(p.client_height()),
            )
        };
        until("the last line, scrolled to", || {
            text(&root, "pre.code").ends_with("Step 199\n") && kept_at_end()
        })
        .await;
        assert!(kept_at_end(), "kept at the end");
        assert!(text(&root, "pre.code").ends_with("Step 199\n"));

        // Scrolled up: new lines don't move it, and a link goes back.
        p.set_scroll_top(0);
        p.dispatch_event(&web_sys::Event::new("scroll").unwrap())
            .unwrap();
        until("the link to the end", || {
            root.query_selector(".code-foot button").unwrap().is_some()
        })
        .await;
        followed.update(|f| f.add(&["Pushed".to_owned()]));
        until("the pushed line", || {
            text(&root, "pre.code").ends_with("Pushed\n")
        })
        .await;
        // A frame for the scroll to the end that shouldn't come.
        settle(50).await;
        assert_eq!(p.scroll_top(), 0);
        let jump = root
            .query_selector(".code-foot button")
            .unwrap()
            .expect("a link to the end");
        jump.unchecked_ref::<web_sys::HtmlElement>().click();
        until("the scroll to the end", || p.scroll_top() > 0).await;
        assert!(p.scroll_top() > 0);

        followed.update(|f| f.over = true);
        until("the count without live", || {
            text(&root, ".code-foot") == "202 lines"
        })
        .await;
        assert_eq!(text(&root, ".code-foot"), "202 lines");
    }
}
