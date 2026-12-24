//! Log in: an email, then the three-word code mailed to it. The api always
//! answers the same to the email step (it doesn't say who's registered); a
//! new code can be sent after a minute. Afterwards, back to where the viewer
//! was (`?next=`), or home.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_query_map};

use crate::api::{Problem, safe_next};
use crate::session::use_session;
use crate::shell::brand::Lockup;

/// How long before another code can be sent (the api's limit).
const RESEND_AFTER_S: u32 = 60;

/// `0:42`.
pub fn countdown(seconds: u32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Email,
    Code,
}

#[component]
pub fn Login() -> impl IntoView {
    let session = use_session();
    let navigate = use_navigate();
    let query = use_query_map();
    let next = move || safe_next(query.with(|q| q.get("next")).as_deref());
    let returning = move || next() != "/";

    let step = RwSignal::new(Step::Email);
    let email = RwSignal::new(String::new());
    let code = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let wait = RwSignal::new(0u32);

    let tick = move || {
        wait.set(RESEND_AFTER_S);
        let handle = set_interval_with_handle(
            move || wait.update(|w| *w = w.saturating_sub(1)),
            std::time::Duration::from_secs(1),
        );
        if let Ok(h) = handle {
            on_cleanup(move || h.clear());
        }
    };

    let send = move || {
        busy.set(true);
        error.set(None);
        leptos::task::spawn_local(async move {
            let body = serde_json::json!({ "email": email.get_untracked().trim() });
            match crate::api::post::<serde_json::Value>("/auth/start", &body).await {
                Ok(_) => {
                    step.set(Step::Code);
                    tick();
                }
                Err(p) => error.set(Some(p.message)),
            }
            busy.set(false);
        });
    };

    let verify = {
        let navigate = navigate.clone();
        move || {
            busy.set(true);
            error.set(None);
            let navigate = navigate.clone();
            leptos::task::spawn_local(async move {
                let body = serde_json::json!({
                    "email": email.get_untracked().trim(),
                    "code": code.get_untracked().trim(),
                    "client": "web",
                });
                match crate::api::post::<serde_json::Value>("/auth/finish", &body).await {
                    Ok(_) => {
                        session.reload();
                        navigate(&next(), Default::default());
                    }
                    Err(Problem { message, .. }) => error.set(Some(message)),
                }
                busy.set(false);
            });
        }
    };

    view! {
        <main class="auth">
            <Lockup size=40 shuffle=true/>
            <div class="card auth-card">
                <div class="stack g-1">
                    <h1 class="title">"Log in"</h1>
                    <Show when=returning>
                        <p class="small muted">"Your session ended. Log in and we’ll take you back to where you were."</p>
                    </Show>
                    <Show when=move || step.get() == Step::Email && !returning()>
                        <p class="small muted">"We’ll email you a login code. No password needed."</p>
                    </Show>
                </div>
                {move || match step.get() {
                    Step::Email => view! {
                        <form class="stack g-4" on:submit=move |e| { e.prevent_default(); send(); }>
                            <div class="field">
                                <label class="label" for="login-email">"University email"</label>
                                <input class="input input-lg" id="login-email" type="email" required autocomplete="email" placeholder="you@ufl.edu"
                                    prop:value=move || email.get() on:input=move |e| email.set(event_target_value(&e))/>
                                <Show when=move || error.get().is_some()>
                                    <span class="field-error" role="alert"><span aria-hidden="true">"✕"</span>{move || error.get().unwrap_or_default()}</span>
                                </Show>
                            </div>
                            <button class="btn btn-primary btn-lg btn-block" type="submit" disabled=move || busy.get() aria-busy=move || busy.get().to_string()>
                                {move || if busy.get() { "Sending…" } else { "Send login code" }}
                            </button>
                        </form>
                    }.into_any(),
                    Step::Code => {
                        let verify = verify.clone();
                        view! {
                            <form class="stack g-4" on:submit=move |e| { e.prevent_default(); verify(); }>
                                <div class="alert alert-info" role="status"><span class="ic" aria-hidden="true">"i"</span><div class="body"><span>"If this email is registered, a login code is on its way."</span></div></div>
                                <div class="row between small">
                                    <span class="muted">{move || email.get()}</span>
                                    <button class="btn-link" type="button" on:click=move |_| { step.set(Step::Email); code.set(String::new()); error.set(None); }>"Use a different email"</button>
                                </div>
                                <div class="field">
                                    <label class="label" for="login-code">"Login code"</label>
                                    <input class="input input-lg mono" id="login-code" required autocomplete="one-time-code" autocapitalize="off" spellcheck="false" placeholder="tiger-maple-river"
                                        aria-invalid=move || error.get().is_some().to_string() aria-describedby="login-code-hint login-code-err"
                                        prop:value=move || code.get() on:input=move |e| code.set(event_target_value(&e))/>
                                    <span class="hint" id="login-code-hint">"Three words. Capitals, spaces and dashes don’t matter."</span>
                                    <Show when=move || error.get().is_some()>
                                        <span class="field-error" id="login-code-err" role="alert"><span aria-hidden="true">"✕"</span>{move || error.get().unwrap_or_default()}</span>
                                    </Show>
                                </div>
                                <button class="btn btn-primary btn-lg btn-block" type="submit" disabled=move || busy.get() aria-busy=move || busy.get().to_string()>
                                    {move || if busy.get() { "Logging in…" } else { "Log in" }}
                                </button>
                                <div class="row between small">
                                    <span class="faint">"Didn’t get it? Check spam."</span>
                                    <Resend wait=wait send=send/>
                                </div>
                            </form>
                        }.into_any()
                    }
                }}
            </div>
            <p class="xs faint" style="text-align: center; max-width: 420px">"Your instructor adds you to courses. If you can’t log in, ask them to check the email they used."</p>
            <Testing/>
        </main>
    }
}

/// How many of someone's courses a testing-mode label names.
const SHOWN_COURSES: usize = 3;

/// One person in testing mode's list: "Dana Reyes · dreyes@ufl.edu · admin ·
/// cop3530-s27 instructor, cop3502-f26 grader".
pub fn testing_label(u: &pedagog_core::api::DevUser) -> String {
    let mut parts = Vec::new();
    if !u.name.is_empty() {
        parts.push(u.name.clone());
    }
    parts.push(u.email.clone());
    if u.role != "student" || u.courses.is_empty() {
        parts.push(u.role.clone());
    }
    if !u.courses.is_empty() {
        let mut shown: Vec<String> = u
            .courses
            .iter()
            .take(SHOWN_COURSES)
            .map(|c| format!("{} {}", c.course, c.role))
            .collect();
        if u.courses.len() > SHOWN_COURSES {
            shown.push(format!("+ {} more", u.courses.len() - SHOWN_COURSES));
        }
        parts.push(shown.join(", "));
    }
    parts.join(" · ")
}

/// Testing mode (the api's `PEDAGOG_DEV_SIGN_IN`): sign in as anyone from a
/// list, no code. Shown only when the api offers it.
#[component]
fn Testing() -> impl IntoView {
    let session = use_session();
    let navigate = use_navigate();
    let query = use_query_map();
    let users = LocalResource::new(|| async {
        crate::api::get::<pedagog_core::api::DevUsers>("/dev/users")
            .await
            .ok()
    });
    let picked = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let sign_in = move || {
        let email = picked.get_untracked();
        if email.is_empty() {
            return;
        }
        busy.set(true);
        error.set(None);
        let navigate = navigate.clone();
        let next = safe_next(query.with_untracked(|q| q.get("next")).as_deref());
        leptos::task::spawn_local(async move {
            let body = serde_json::json!({ "email": email });
            match crate::api::post::<serde_json::Value>("/dev/sign-in", &body).await {
                Ok(_) => {
                    session.reload();
                    navigate(&next, Default::default());
                }
                Err(Problem { message, .. }) => error.set(Some(message)),
            }
            busy.set(false);
        });
    };
    move || {
        let list = users.get().flatten()?;
        if picked.get_untracked().is_empty()
            && let Some(first) = list.users.first()
        {
            picked.set(first.email.clone());
        }
        let options = list
            .users
            .iter()
            .map(|u| view! { <option value=u.email.clone()>{testing_label(u)}</option> })
            .collect_view();
        let sign_in = sign_in.clone();
        Some(view! {
            <div class="card auth-card testing" role="region" aria-label="Testing mode">
                <div class="stack g-1">
                    <span class="badge b-warn" style="width: fit-content">"Testing mode"</span>
                    <p class="small muted">"Sign in as anyone, with no code. Never use testing mode where real people sign in."</p>
                </div>
                <form class="stack g-3" on:submit=move |e| { e.prevent_default(); sign_in(); }>
                    <div class="field">
                        <label class="label" for="testing-user">{format!("Sign in as ({} people)", list.users.len())}</label>
                        <select class="input" id="testing-user" prop:value=move || picked.get()
                            on:change=move |e| picked.set(event_target_value(&e))>{options}</select>
                    </div>
                    <Show when=move || error.get().is_some()>
                        <span class="field-error" role="alert"><span aria-hidden="true">"✕"</span>{move || error.get().unwrap_or_default()}</span>
                    </Show>
                    <button class="btn btn-block" type="submit" disabled=move || busy.get()>
                        {move || if busy.get() { "Signing in…" } else { "Sign in" }}
                    </button>
                </form>
            </div>
        })
    }
}

/// "Resend code", held back while `wait` (seconds) counts down.
#[component]
fn Resend(wait: RwSignal<u32>, send: impl Fn() + Copy + Send + Sync + 'static) -> impl IntoView {
    // (A bare `>` in a view! attribute would end the tag: keep comparisons in a block.)
    let waiting = move || wait.get() > 0;
    view! {
        <button class="btn btn-ghost btn-sm" type="button" disabled=waiting on:click=move |_| send()>
            {move || if waiting() { format!("Resend in {}", countdown(wait.get())) } else { "Resend code".into() }}
        </button>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn testing_labels_name_the_person_and_their_roles() {
        use pedagog_core::api::{DevCourseRole, DevUser};
        let course = |c: &str, r: &str| DevCourseRole {
            course: c.into(),
            role: r.into(),
        };
        let dana = DevUser {
            email: "dreyes@ufl.edu".into(),
            name: "Dana Reyes".into(),
            role: "admin".into(),
            courses: vec![
                course("cop3530-s27", "instructor"),
                course("cop3502-f26", "grader"),
            ],
        };
        assert_eq!(
            testing_label(&dana),
            "Dana Reyes · dreyes@ufl.edu · admin · cop3530-s27 instructor, cop3502-f26 grader"
        );
        let ada = DevUser {
            email: "a.okafor@ufl.edu".into(),
            name: "Ada Okafor".into(),
            role: "student".into(),
            courses: vec![course("cop3530-s27", "student")],
        };
        assert_eq!(
            testing_label(&ada),
            "Ada Okafor · a.okafor@ufl.edu · cop3530-s27 student",
            "a student's global role adds nothing"
        );
        let unnamed = DevUser {
            email: "x@ufl.edu".into(),
            name: String::new(),
            role: "student".into(),
            courses: vec![],
        };
        assert_eq!(testing_label(&unnamed), "x@ufl.edu · student");
        let busy = DevUser {
            courses: (1..=5)
                .map(|i| course(&format!("c{i}"), "student"))
                .collect(),
            ..ada
        };
        assert_eq!(
            testing_label(&busy),
            "Ada Okafor · a.okafor@ufl.edu · c1 student, c2 student, c3 student, + 2 more"
        );
    }

    #[test]
    fn countdowns_read_as_minutes_and_seconds() {
        assert_eq!(countdown(60), "1:00");
        assert_eq!(countdown(42), "0:42");
        assert_eq!(countdown(5), "0:05");
    }
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod browser {
    use leptos_router::components::Router;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    use super::*;
    use crate::testing::{all, mount, text, until};

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    async fn resend_waits_out_its_countdown_then_sends() {
        let sent = RwSignal::new(0);
        let wait = RwSignal::new(47u32);
        let page =
            mount(move || view! { <Resend wait=wait send=move || sent.update(|n| *n += 1)/> });
        let button: web_sys::HtmlElement = all(&page, "button")[0].clone().unchecked_into();
        assert_eq!(
            page.text_content().unwrap_or_default(),
            "Resend in 0:47",
            "only the button's words"
        );
        assert!(button.has_attribute("disabled"));
        wait.set(0);
        until("the button enabled", || !button.has_attribute("disabled")).await;
        assert!(!button.has_attribute("disabled"));
        assert_eq!(button.text_content().unwrap_or_default(), "Resend code");
        button.click();
        assert_eq!(sent.get_untracked(), 1, "the click reaches send");
    }

    #[wasm_bindgen_test]
    async fn the_email_step_comes_first_and_refusals_show_inline() {
        let page = mount(|| {
            crate::session::provide();
            view! { <Router><Login/></Router> }
        });
        assert_eq!(text(&page, "h1"), "Log in");
        assert_eq!(all(&page, "#login-email").len(), 1);
        assert_eq!(
            all(&page, "#login-code").len(),
            0,
            "the code comes after the email"
        );
        let input: web_sys::HtmlInputElement =
            all(&page, "#login-email")[0].clone().unchecked_into();
        input.set_value("ana@ufl.edu");
        input
            .dispatch_event(&web_sys::Event::new("input").unwrap())
            .unwrap();
        let form: web_sys::HtmlFormElement = all(&page, "form")[0].clone().unchecked_into();
        form.request_submit().unwrap();
        // No api behind the test page: the reply is refused, and says so beside the field.
        until("the refusal", || !all(&page, ".field-error").is_empty()).await;
        assert_eq!(all(&page, ".field-error").len(), 1, "{}", page.inner_html());
        assert_eq!(all(&page, "#login-code").len(), 0);
    }
}
