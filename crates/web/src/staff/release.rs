//! Releasing results from the overview, and taking a release back: each asks
//! first and says what students see, then what happened (with the api's
//! warning).

use crate::components::Said;
use leptos::prelude::*;
use pedagog_core::api::{Released, Unreleased};

/// Which change the dialog asks about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Release,
    TakeBack,
}

/// The dialog for `asking`, while there is one. Kept by the page above the
/// data it refetches, so the refresh after it's done doesn't close it.
pub fn dialog(
    base: impl Fn() -> String + Send + Sync + 'static,
    asking: RwSignal<Option<Ask>>,
    done: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    move || {
        asking.get().map(|ask| {
            view! { <Release base=base() ask=ask close=move || asking.set(None) done=done/> }
        })
    }
}

fn students(n: usize) -> String {
    match n {
        1 => "1 student".to_owned(),
        n => format!("{n} students"),
    }
}

/// What releasing did, in a sentence.
pub fn released_words(r: &Released) -> String {
    match (r.already, r.told) {
        (true, _) => "Results were already released.".to_owned(),
        (false, 0) => "Results are released.".to_owned(),
        (false, n) => format!(
            "Results are released; {} {} emailed.",
            students(n),
            if n == 1 { "is" } else { "are" }
        ),
    }
}

/// The api's warning as a sentence.
pub fn warning_words(w: &str) -> String {
    let mut c = w.chars();
    let first: String = c
        .next()
        .map(|f| f.to_uppercase().collect())
        .unwrap_or_default();
    let rest = c.as_str().trim_end_matches('.');
    format!("{first}{rest}.")
}

/// What happened: a sentence, and the api's warning if it gave one.
#[derive(Clone, Debug, PartialEq)]
struct Said {
    words: String,
    warning: Option<String>,
}

/// What the dialog says before anything happens.
fn asked(ask: Ask) -> AnyView {
    match ask {
        Ask::Release => view! {
            <p>"Students will see the scores and details marked "<span class="mono">"after_publish"</span>" right away, and those marked "<span class="mono">"after_end"</span>" too, without waiting for the deadline. Anything marked "<span class="mono">"hidden"</span>" stays hidden."</p>
            <p>"Each student with a submission that counts is emailed that results are out (without scores)."</p>
        }
        .into_any(),
        Ask::TakeBack => view! {
            <p>"Scores and details marked "<span class="mono">"after_publish"</span>" are hidden from students again, and those marked "<span class="mono">"after_end"</span>" until the deadline passes."</p>
            <div class="alert alert-warn"><span class="ic" aria-hidden="true">"!"</span><div class="body">
                <span>"Students may already have seen them: taking the release back doesn’t undo that. Releasing again emails them again."</span>
            </div></div>
        }
        .into_any(),
    }
}

#[component]
fn Release(
    base: String,
    ask: Ask,
    close: impl Fn() + Copy + Send + Sync + 'static,
    done: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let busy = RwSignal::new(false);
    let refused = RwSignal::new(None::<String>);
    let said = RwSignal::new(None::<Said>);
    let path = format!("{base}/release");
    let go = move |_| {
        busy.set(true);
        refused.set(None);
        let path = path.clone();
        leptos::task::spawn_local(async move {
            let got = match ask {
                Ask::Release => crate::api::post::<Released>(&path, &serde_json::json!({}))
                    .await
                    .map(|r| Said {
                        words: released_words(&r),
                        warning: None,
                    }),
                Ask::TakeBack => crate::api::delete::<Unreleased>(&path).await.map(|u| Said {
                    words: "Results are no longer released.".to_owned(),
                    warning: u.warning.as_deref().map(warning_words),
                }),
            };
            match got {
                Ok(s) => {
                    said.set(Some(s));
                    done();
                }
                Err(p) => refused.set(Some(p.message)),
            }
            busy.set(false);
        });
    };
    let (title, label, class) = match ask {
        Ask::Release => ("Release results?", "Release results", "btn btn-primary"),
        Ask::TakeBack => ("Take back the release?", "Take back", "btn btn-danger"),
    };
    view! {
        <div class="backdrop">
            <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="rel-h">
                <h2 class="dialog-h" id="rel-h">{title}</h2>
                <div class="dialog-b stack g-4">
                    {move || match said.get() {
                        Some(s) => view! {
                            <p role="status">{s.words}</p>
                            {s.warning.map(|w| view! {
                                <div class="alert alert-warn"><span class="ic" aria-hidden="true">"!"</span><div class="body"><span>{w}</span></div></div>
                            })}
                        }
                        .into_any(),
                        None => view! {
                            {asked(ask)}
                            {move || refused.get().map(|m| view! {
                                <div class="alert alert-fail" role="alert"><span class="ic" aria-hidden="true">"✕"</span><div class="body"><Said text=m/></div></div>
                            })}
                        }
                        .into_any(),
                    }}
                </div>
                <div class="dialog-f">
                    {move || if said.with(Option::is_some) {
                        view! { <button class="btn btn-primary" type="button" on:click=move |_| close()>"Done"</button> }.into_any()
                    } else {
                        view! {
                            <button class="btn btn-ghost" type="button" on:click=move |_| close()>"Cancel"</button>
                            <button class=class type="button" disabled=move || busy.get() on:click=go.clone()>{label}</button>
                        }
                        .into_any()
                    }}
                </div>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releasing_says_who_is_emailed() {
        let r = |already, told| Released {
            released: true,
            already,
            told,
        };
        assert_eq!(released_words(&r(false, 0)), "Results are released.");
        assert_eq!(
            released_words(&r(false, 1)),
            "Results are released; 1 student is emailed."
        );
        assert_eq!(
            released_words(&r(false, 12)),
            "Results are released; 12 students are emailed."
        );
        assert_eq!(
            released_words(&r(true, 0)),
            "Results were already released."
        );
    }

    #[test]
    fn the_apis_warning_reads_as_a_sentence() {
        assert_eq!(
            warning_words("students may already have seen the released results"),
            "Students may already have seen the released results."
        );
        assert_eq!(warning_words("Done."), "Done.");
    }
}
