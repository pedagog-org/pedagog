//! Pieces the pages share, each drawn with pedagog.css's classes.

pub mod ansi;
pub mod dropzone;
pub mod icons;
pub mod results;
pub mod steps;

use leptos::prelude::*;
use pedagog_core::api::DatesView;

use crate::api::Problem;
use crate::describe::{Badge as Words, Moments};

/// Text with its `` `code` `` spans as `<code>`; the rest stays plain text.
#[component]
pub fn Coded(text: String) -> impl IntoView {
    crate::describe::code_spans(&text)
        .into_iter()
        .map(|p| match p {
            crate::describe::Piece::Text(t) => t.to_owned().into_any(),
            crate::describe::Piece::Code(c) => {
                view! { <code class="inline">{c.to_owned()}</code> }.into_any()
            }
        })
        .collect_view()
}

/// A warning: its text, its `- ` lines as a list, and its `help:` line (if
/// any) below it.
#[component]
pub fn Warned(text: String) -> impl IntoView {
    use crate::describe::{Block, warning_parts};
    let parts = warning_parts(&text);
    view! {
        {parts.blocks.into_iter().map(|b| match b {
            Block::Text(t) => view! { <span class="small"><Coded text=t/></span> }.into_any(),
            Block::List(items) => view! {
                <ul class="small warned-list">
                    {items.into_iter().map(|i| view! { <li><Coded text=i/></li> }).collect_view()}
                </ul>
            }.into_any(),
        }).collect_view()}
        {parts.help.map(|h| view! { <span class="small muted">"help: "<Coded text=h/></span> })}
    }
}

/// A badge: glyph and words in the badge's colour.
#[component]
pub fn Badge(words: Words, #[prop(optional)] style: &'static str) -> impl IntoView {
    view! {
        <span class=format!("badge {}", words.class) style=style>
            <span class="gl" aria-hidden="true">{words.glyph}</span>
            {words.text}
        </span>
    }
}

/// The dates, formatted in the viewer's zone.
pub fn moments(d: &DatesView) -> Moments {
    let at = |s: &Option<String>| {
        s.as_deref()
            .filter(|s| *s != "always")
            .and_then(crate::time::moment)
    };
    Moments {
        open: at(&d.open),
        due: at(&d.due),
        late_due: at(&d.late_due),
        late_always: d.late_due.as_deref() == Some("always"),
    }
}

/// A time with its zone on hover, as `<time>`.
#[component]
pub fn When(rfc3339: String) -> impl IntoView {
    let m = crate::time::moment(&rfc3339).unwrap_or_default();
    view! { <time class="t" datetime=rfc3339 title=m.zone>{m.text}</time> }
}

/// A refusal or failure, said plainly.
#[component]
pub fn Failed(problem: Problem) -> impl IntoView {
    view! {
        <div class="alert alert-fail" role="alert">
            <span class="ic" aria-hidden="true">"✕"</span>
            <div class="body"><Said text=problem.message/></div>
        </div>
    }
}

/// A message as text, or, when it has several lines (a rustc-style refusal
/// with `-->` and `help:`, a traceback), in a code box that keeps them.
#[component]
pub fn Said(text: String) -> impl IntoView {
    if text.contains('\n') {
        view! { <pre class="code small err-box">{text}</pre> }.into_any()
    } else {
        view! { <span>{text}</span> }.into_any()
    }
}

/// Grey bars while something loads.
#[component]
pub fn Loading(#[prop(default = 3)] rows: usize) -> impl IntoView {
    view! {
        <div class="card card-pad stack g-3" aria-busy="true">
            {(0..rows)
                .map(|i| view! { <div class="sk sk-build" style=format!("width: {}%", 40 + (i * 17) % 45)></div> })
                .collect_view()}
        </div>
    }
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod browser {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    use super::*;
    use crate::testing::{all, mount, text, until};

    wasm_bindgen_test_configure!(run_in_browser);

    const REFUSAL: &str = "environment.toolchains[0]: `version:` is no longer a key\n --> assignment.yml:8:7\n  |\n8 |     - { version: python:3.12 }\n  |       ^\nhelp: write `id: python:3.12`";

    /// Drawn with pedagog.css in a frame of its own: its lines kept, in the
    /// code font so the `^` stays under what it points at.
    #[wasm_bindgen_test]
    async fn a_refusal_of_several_lines_keeps_them() {
        let page = mount(|| {
            view! { <Failed problem=Problem { status: 422, message: REFUSAL.into() }/> }
        });
        assert_eq!(all(&page, ".alert-fail .body pre.code").len(), 1);
        assert_eq!(text(&page, ".alert-fail .body pre"), REFUSAL);

        let document = web_sys::window()
            .and_then(|w| w.document())
            .expect("a document");
        let frame = document.create_element("iframe").expect("an iframe");
        frame
            .set_attribute(
                "srcdoc",
                &format!(
                    "<style>{}</style>{}",
                    include_str!("../../style/pedagog.css"),
                    page.inner_html()
                ),
            )
            .expect("the page");
        document
            .body()
            .expect("a body")
            .append_child(&frame)
            .expect("appended");
        let inner = || -> web_sys::Document {
            js_sys::Reflect::get(&frame, &"contentDocument".into())
                .expect("its document")
                .unchecked_into()
        };
        until("the frame's page", || {
            inner().ready_state() == "complete"
                && inner().query_selector("pre").ok().flatten().is_some()
        })
        .await;
        let inner = inner();
        let pre = inner
            .query_selector("pre")
            .ok()
            .flatten()
            .expect("rendered");
        let style = inner
            .default_view()
            .and_then(|w| w.get_computed_style(&pre).ok().flatten())
            .expect("a style");
        assert_eq!(
            style.get_property_value("white-space").ok().as_deref(),
            Some("pre-wrap")
        );
        assert!(
            style
                .get_property_value("font-family")
                .unwrap_or_default()
                .contains("Plex Mono")
        );
    }

    #[wasm_bindgen_test]
    fn a_one_line_refusal_stays_text() {
        let page = mount(|| {
            view! { <Failed problem=Problem { status: 403, message: "only instructors can do that".into() }/> }
        });
        assert!(all(&page, "pre").is_empty());
        assert_eq!(
            text(&page, ".alert-fail .body span"),
            "only instructors can do that"
        );
    }
}
