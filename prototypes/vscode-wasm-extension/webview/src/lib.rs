//! Throwaway spike: a Leptos page inside the sidebar webview. It asks the extension
//! (not the agent: the webview runs in the student's browser) via `postMessage`.

use leptos::prelude::*;
use wasm_bindgen::prelude::*;
use web_sys::MessageEvent;

#[wasm_bindgen]
extern "C" {
    #[derive(Clone)]
    type VsCodeApi;
    #[wasm_bindgen(js_name = acquireVsCodeApi)]
    fn acquire_vs_code_api() -> VsCodeApi;
    #[wasm_bindgen(method, js_name = postMessage)]
    fn post_message(this: &VsCodeApi, message: &JsValue);
}

fn ping(vscode: &VsCodeApi) {
    let message = js_sys::Object::new();
    js_sys::Reflect::set(&message, &"type".into(), &"ping".into()).unwrap();
    vscode.post_message(&message);
}

#[component]
fn App() -> impl IntoView {
    let vscode = acquire_vs_code_api();
    let (reply, set_reply) = signal(String::from("waiting…"));
    let (count, set_count) = signal(0u32);
    let handle = window_event_listener(leptos::ev::message, move |e: MessageEvent| {
        let text = js_sys::Reflect::get(&e.data(), &"text".into())
            .ok()
            .and_then(|v| v.as_string());
        if let Some(text) = text {
            set_reply.set(text);
            set_count.update(|n| *n += 1);
        }
    });
    on_cleanup(move || handle.remove());
    ping(&vscode);
    view! {
        <h3>"Pedagog (Leptos)"</h3>
        <p>"Agent: " {reply} " (" {count} " replies)"</p>
        <button on:click=move |_| ping(&vscode)>"Ping the agent"</button>
    }
}

#[wasm_bindgen(start)]
pub fn start() {
    leptos::mount::mount_to_body(App);
}
