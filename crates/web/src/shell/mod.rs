//! The app shell: the top bar, the course nav, and the layout every signed-in
//! page sits in. Pages are wrapped in [`Shell`], which also sends anyone not
//! logged in to the login page (and back afterwards).

pub mod brand;
pub mod menu;
pub mod nav;
pub mod topbar;

use leptos::prelude::*;
use leptos_router::hooks::{use_location, use_navigate};

use crate::session::use_session;

/// A signed-in page: the top bar, and, inside a course, its nav beside the
/// page. Shows the loading mark until the session is known.
#[component]
pub fn Shell(
    #[prop(optional, into)] course: Option<Signal<String>>,
    children: ChildrenFn,
) -> impl IntoView {
    let session = use_session();
    let location = use_location();
    let navigate = use_navigate();
    Effect::new(move || {
        if session.loaded() && session.me().is_none() {
            let here = format!("{}{}", location.pathname.get(), location.search.get());
            navigate(&crate::api::login_url(&here), Default::default());
        }
    });
    move || {
        if session.me().is_none() {
            return view! {
                <div class="auth">
                    <div class="loader" role="status">
                        <brand::Mark size=28 motion=brand::Motion::Loading/>
                        <span>"Loading…"</span>
                    </div>
                </div>
            }
            .into_any();
        }
        let children = children.clone();
        view! {
            <topbar::TopBar course=course/>
            <div class="layout">
                {course.map(|c| view! { <nav::CourseNav course=c/> })}
                <main class="main" id="main">{children()}</main>
            </div>
        }
        .into_any()
    }
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod tests {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    /// In a 780px-wide frame (its media queries use its own width), between
    /// the phone breakpoint (760px) and the sidebar's 232px plus the content's
    /// 560px basis (792px), where the content used to wrap under the sidebar.
    #[wasm_bindgen_test]
    async fn the_content_stays_beside_the_sidebar_above_the_phone_width() {
        let document = web_sys::window()
            .and_then(|w| w.document())
            .expect("a document");
        let frame = document.create_element("iframe").expect("an iframe");
        frame
            .set_attribute("style", "width: 780px; height: 300px; border: 0")
            .expect("a style");
        frame
            .set_attribute(
                "srcdoc",
                &format!(
                    "<style>body {{ margin: 0 }} {}</style><div class=\"layout\"><div class=\"nav-col\">nav</div><main class=\"main\">content</main></div>",
                    include_str!("../../style/pedagog.css")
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
        crate::testing::until("the frame's page", || {
            inner().ready_state() == "complete"
                && inner().query_selector(".main").ok().flatten().is_some()
        })
        .await;
        let inner = inner();
        let top = |sel: &str| {
            inner
                .query_selector(sel)
                .ok()
                .flatten()
                .expect("rendered")
                .unchecked_into::<web_sys::HtmlElement>()
                .offset_top()
        };
        assert_eq!(
            top(".main"),
            top(".nav-col"),
            "the content wrapped under the sidebar"
        );
    }
}
