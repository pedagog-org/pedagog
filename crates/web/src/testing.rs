//! Component tests in a headless browser (`cargo xtask web-test`): mount a
//! view into its own element and look at the DOM it made.

use leptos::prelude::*;
use wasm_bindgen::{JsCast, JsValue};

/// A fresh element in the page with `view` mounted in it (left mounted).
pub fn mount<V: IntoView + 'static>(view: impl FnOnce() -> V + 'static) -> web_sys::HtmlElement {
    let document = web_sys::window()
        .and_then(|w| w.document())
        .expect("a document");
    let root: web_sys::HtmlElement = document
        .create_element("div")
        .expect("an element")
        .unchecked_into();
    document
        .body()
        .expect("a body")
        .append_child(&root)
        .expect("appended");
    std::mem::forget(leptos::mount::mount_to(root.clone(), view));
    root
}

/// A reactive owner for a test that makes signals and effects without
/// mounting, with the executor effects run on (mounting starts it otherwise).
pub fn owner() -> Owner {
    let _ = any_spawner::Executor::init_wasm_bindgen();
    let owner = Owner::new();
    owner.set();
    owner
}

/// Every element under `root` matching `selector`.
pub fn all(root: &web_sys::HtmlElement, selector: &str) -> Vec<web_sys::Element> {
    let list = root.query_selector_all(selector).expect("a selector");
    (0..list.length())
        .filter_map(|i| list.item(i)?.dyn_into().ok())
        .collect()
}

/// The text of the first element matching `selector`.
pub fn text(root: &web_sys::HtmlElement, selector: &str) -> String {
    root.query_selector(selector)
        .ok()
        .flatten()
        .and_then(|e| e.text_content())
        .unwrap_or_default()
}

/// The api's replies in place of the network, by `"METHOD /api/path"`; a
/// key's replies come in turn, the last repeating. Asking for another key
/// gets a 404. Lasts until the next call.
pub struct FakeApi {
    calls: js_sys::Array,
}

impl FakeApi {
    pub fn new(replies: &[(&str, u16, &str)]) -> Self {
        let table = js_sys::Map::new();
        for (key, status, body) in replies {
            let key = wasm_bindgen::JsValue::from_str(key);
            let list = match table.get(&key).dyn_into::<js_sys::Array>() {
                Ok(list) => list,
                Err(_) => {
                    let list = js_sys::Array::new();
                    table.set(&key, &list);
                    list
                }
            };
            list.push(&js_sys::Array::of2(&(*status).into(), &(*body).into()));
        }
        let calls = js_sys::Array::new();
        let make = js_sys::Function::new_with_args(
            "table, calls",
            r#"return (input, init) => {
                const r = new Request(input, init);
                const u = new URL(r.url);
                const key = r.method + " " + u.pathname + u.search;
                calls.push(key);
                const list = table.get(key);
                const [status, body] = !list ? [404, "{}"] : list.length > 1 ? list.shift() : list[0];
                return Promise.resolve(new Response(body, { status, headers: { "content-type": "application/json" } }));
            };"#,
        );
        let fetch = make
            .call2(&wasm_bindgen::JsValue::NULL, &table, &calls)
            .expect("a fake fetch");
        let window = web_sys::window().expect("a window");
        js_sys::Reflect::set(&window, &"fetch".into(), &fetch).expect("fetch replaced");
        Self { calls }
    }

    /// What was asked so far under `/api{prefix}`, as `"METHOD /api/path"`
    /// (pages other tests left mounted fetch too).
    pub fn calls(&self, prefix: &str) -> Vec<String> {
        let under = format!(" /api{prefix}");
        self.calls
            .iter()
            .filter_map(|c| c.as_string())
            .filter(|c| c.contains(&under))
            .collect()
    }
}

/// Wait `ms`, for a check that something does *not* happen (wait for what
/// does happen with [`until`]).
pub async fn settle(ms: u64) {
    let (done, wait) = futures::channel::oneshot::channel::<()>();
    set_timeout(
        move || {
            let _ = done.send(());
        },
        std::time::Duration::from_millis(ms),
    );
    let _ = wait.await;
}

/// Poll `ready` until it holds, for up to 2 s: on a busy runner a fetch and
/// its render can take longer than a fixed wait.
pub async fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let give_up = js_sys::Date::now() + 2000.0;
    while !ready() {
        assert!(js_sys::Date::now() < give_up, "waited 2s for {what}");
        settle(1).await;
    }
}

/// `html` in a frame `width` px wide with pedagog.css (its media queries
/// use the frame's width), inside the app's `.pgc` with IBM Plex Sans
/// loaded, so text measures as it does in the app, once `ready` matches.
pub async fn framed(html: &str, width: u32, ready: &str) -> web_sys::Document {
    let document = web_sys::window()
        .and_then(|w| w.document())
        .expect("a document");
    let frame = document.create_element("iframe").expect("an iframe");
    frame
        .set_attribute(
            "style",
            &format!("width: {width}px; height: 300px; border: 0"),
        )
        .expect("a style");
    frame
        .set_attribute(
            "srcdoc",
            &format!(
                "<style>{} body {{ margin: 0 }} {}</style><div class=\"pgc\">{html}</div>",
                plex_sans(),
                include_str!("../style/pedagog.css")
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
            && inner().query_selector(ready).ok().flatten().is_some()
    })
    .await;
    let fonts = js_sys::Reflect::get(&inner(), &"fonts".into()).expect("its fonts");
    let call = |name: &str| -> JsValue {
        let f: js_sys::Function = js_sys::Reflect::get(&fonts, &name.into())
            .expect("a FontFaceSet method")
            .unchecked_into();
        f.call1(&fonts, &PLEX.into()).expect("a call")
    };
    call("load");
    until("IBM Plex Sans", || call("check").as_bool() == Some(true)).await;
    inner()
}

const PLEX: &str = "500 12px 'IBM Plex Sans'";

/// The app's sans face (its Latin-1 file, 400 to 700) as an `@font-face`
/// with a data URL: a srcdoc frame can't fetch the app's fonts/.
fn plex_sans() -> String {
    let bytes = include_bytes!("../assets/fonts/plex-sans-latin1.woff2");
    let binary: String = bytes.iter().map(|&b| b as char).collect();
    let encoded = web_sys::window()
        .expect("a window")
        .btoa(&binary)
        .expect("base64");
    format!(
        "@font-face {{ font-family: 'IBM Plex Sans'; font-weight: 400 700; src: url(data:font/woff2;base64,{encoded}) format('woff2'); }}"
    )
}

/// Click the tests-head's button twice: it opens all `n` tests and then
/// says "Close all", and closes them and says "Open all" again.
pub async fn opens_and_closes_all(root: &web_sys::HtmlElement, n: usize) {
    let button = || {
        root.query_selector(".tests-head .hbtn")
            .unwrap()
            .expect("an Open all button")
            .unchecked_into::<web_sys::HtmlElement>()
    };
    let says = || {
        let b = button();
        (
            b.get_attribute("aria-label").unwrap_or_default(),
            b.get_attribute("data-tip").unwrap_or_default(),
        )
    };
    let icon = || attr(&button(), "path", "d");
    assert_eq!(says(), ("Open all".into(), "Open all".into()));
    let expand = icon();
    button().click();
    until("every test open", || {
        all(root, "details.test[open]").len() == n
    })
    .await;
    until("Close all", || {
        says() == ("Close all".into(), "Close all".into())
    })
    .await;
    assert_ne!(icon(), expand, "the icon flips");
    button().click();
    until("every test closed", || {
        all(root, "details.test[open]").is_empty()
    })
    .await;
    until("Open all", || {
        says() == ("Open all".into(), "Open all".into())
    })
    .await;
    assert_eq!(icon(), expand);
}

fn attr(root: &web_sys::HtmlElement, selector: &str, name: &str) -> String {
    root.query_selector(selector)
        .ok()
        .flatten()
        .and_then(|e| e.get_attribute(name))
        .unwrap_or_default()
}
