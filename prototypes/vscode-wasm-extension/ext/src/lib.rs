//! Throwaway spike: a VS Code extension written in Rust, loaded by wasm-bindgen's
//! `--target nodejs` output as the manifest's `main`. No hand-written JS.

use js_sys::{Array, Function, Object, Reflect};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;

const AGENT: &str = "http://127.0.0.1:7777";

// Straight from the `vscode` module: wasm-bindgen emits `require('vscode')`.
#[wasm_bindgen(module = "vscode")]
extern "C" {
    #[wasm_bindgen(js_namespace = window, js_name = createOutputChannel)]
    fn create_output_channel(name: &str, options: &JsValue) -> LogOutputChannel;

    #[wasm_bindgen(js_namespace = window, js_name = createStatusBarItem)]
    fn create_status_bar_item(alignment: i32, priority: f64) -> StatusBarItem;

    #[wasm_bindgen(js_namespace = window, js_name = showInformationMessage)]
    async fn show_information_message(message: &str, action: &str) -> JsValue;

    #[wasm_bindgen(js_namespace = window, js_name = registerWebviewViewProvider)]
    fn register_webview_view_provider(id: &str, provider: &Object) -> JsValue;

    #[wasm_bindgen(js_namespace = commands, js_name = registerCommand)]
    fn register_command(id: &str, callback: &Function) -> JsValue;

    #[wasm_bindgen(js_namespace = commands, js_name = executeCommand, catch)]
    async fn execute_command(id: &str) -> Result<JsValue, JsValue>;

    type Uri;
    #[wasm_bindgen(static_method_of = Uri, js_name = joinPath)]
    fn join_path(base: &Uri, segment: &str) -> Uri;
    #[wasm_bindgen(method, js_name = toString)]
    fn to_string(this: &Uri) -> String;
    #[wasm_bindgen(method, getter)]
    fn path(this: &Uri) -> String;

    #[wasm_bindgen(js_namespace = window, js_name = registerFileDecorationProvider)]
    fn register_file_decoration_provider(provider: &Object) -> JsValue;

    // Classes constructed from Rust: `new vscode.EventEmitter()` etc.
    #[derive(Clone)]
    type EventEmitter;
    #[wasm_bindgen(constructor)]
    fn new() -> EventEmitter;
    #[wasm_bindgen(method, getter)]
    fn event(this: &EventEmitter) -> JsValue;
    #[wasm_bindgen(method)]
    fn fire(this: &EventEmitter, data: &JsValue);

    type ThemeColor;
    #[wasm_bindgen(constructor)]
    fn new(id: &str) -> ThemeColor;

    type FileDecoration;
    #[wasm_bindgen(constructor)]
    fn new(badge: &str, tooltip: &str, color: &ThemeColor) -> FileDecoration;
}

// Interfaces only (no runtime value to import), and Node's globals.
#[wasm_bindgen]
extern "C" {
    #[derive(Clone)]
    pub type ExtensionContext;
    #[wasm_bindgen(method, getter)]
    fn subscriptions(this: &ExtensionContext) -> Array;
    #[wasm_bindgen(method, getter, js_name = extensionUri)]
    fn extension_uri(this: &ExtensionContext) -> Uri;

    #[derive(Clone)]
    type LogOutputChannel;
    #[wasm_bindgen(method)]
    fn info(this: &LogOutputChannel, message: &str);
    #[wasm_bindgen(method)]
    fn error(this: &LogOutputChannel, message: &str);

    #[derive(Clone)]
    type StatusBarItem;
    #[wasm_bindgen(method, setter)]
    fn set_text(this: &StatusBarItem, text: &str);
    #[wasm_bindgen(method, setter)]
    fn set_tooltip(this: &StatusBarItem, text: &str);
    #[wasm_bindgen(method, setter)]
    fn set_command(this: &StatusBarItem, command: &str);
    #[wasm_bindgen(method)]
    fn show(this: &StatusBarItem);

    type WebviewView;
    #[wasm_bindgen(method, getter)]
    fn webview(this: &WebviewView) -> Webview;

    #[derive(Clone)]
    type Webview;
    #[wasm_bindgen(method, setter)]
    fn set_options(this: &Webview, options: &JsValue);
    #[wasm_bindgen(method, setter)]
    fn set_html(this: &Webview, html: &str);
    #[wasm_bindgen(method, getter, js_name = cspSource)]
    fn csp_source(this: &Webview) -> String;
    #[wasm_bindgen(method, js_name = asWebviewUri)]
    fn as_webview_uri(this: &Webview, uri: &Uri) -> Uri;
    #[wasm_bindgen(method, js_name = postMessage)]
    fn post_message(this: &Webview, message: &JsValue) -> JsValue;
    #[wasm_bindgen(method, js_name = onDidReceiveMessage)]
    fn on_did_receive_message(this: &Webview, callback: &Function) -> JsValue;

    // Node 22's global fetch; wasm32-unknown-unknown has no sockets of its own.
    #[wasm_bindgen(js_name = fetch, catch)]
    async fn fetch(url: &str) -> Result<JsValue, JsValue>;
    type Response;
    #[wasm_bindgen(method, getter)]
    fn status(this: &Response) -> u16;
    #[wasm_bindgen(method, catch)]
    async fn text(this: &Response) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = process, js_name = version, thread_local_v2)]
    static NODE_VERSION: String;
}

fn object(fields: &[(&str, JsValue)]) -> JsValue {
    let o = Object::new();
    for (k, v) in fields {
        Reflect::set(&o, &JsValue::from_str(k), v).unwrap();
    }
    o.into()
}

async fn ask_agent(path: &str) -> Result<String, String> {
    let url = format!("{AGENT}{path}");
    let response: Response = fetch(&url)
        .await
        .map_err(|e| format!("{e:?}"))?
        .unchecked_into();
    let body = response.text().await.map_err(|e| format!("{e:?}"))?;
    Ok(format!(
        "{} {}",
        response.status(),
        body.as_string().unwrap_or_default()
    ))
}

fn keep(ctx: &ExtensionContext, disposable: JsValue) {
    ctx.subscriptions().push(&disposable);
}

#[wasm_bindgen]
pub fn activate(ctx: ExtensionContext) {
    let log = create_output_channel("Pedagog", &object(&[("log", JsValue::TRUE)]));
    let version = ["extension", "packageJSON", "version"]
        .iter()
        .try_fold(JsValue::from(ctx.clone()), |v, k| {
            Reflect::get(&v, &(*k).into())
        })
        .ok()
        .and_then(|v| v.as_string());
    log.info(&format!(
        "activate: Rust via wasm-bindgen, Node {}, extension {version:?} at {}",
        NODE_VERSION.with(String::clone),
        ctx.extension_uri().to_string()
    ));

    let status = create_status_bar_item(1, 100.0);
    status.set_text("$(clock) Pedagog: starting");
    status.set_tooltip("Set from Rust");
    status.set_command("pedagog.ping");
    status.show();
    keep(&ctx, status.clone().into());

    let decorations_changed = EventEmitter::new();
    keep(&ctx, decorations_changed.clone().into());
    let decorate = {
        let log = log.clone();
        Closure::<dyn FnMut(Uri) -> JsValue>::new(move |uri: Uri| {
            let path = uri.path();
            if !path.ends_with(".py") {
                return JsValue::UNDEFINED;
            }
            log.info(&format!("provideFileDecoration: {path}"));
            FileDecoration::new(
                "✓",
                "Checkpointed (from Rust)",
                &ThemeColor::new("charts.green"),
            )
            .into()
        })
    };
    let provider = Object::new();
    Reflect::set(
        &provider,
        &"onDidChangeFileDecorations".into(),
        &decorations_changed.event(),
    )
    .unwrap();
    Reflect::set(
        &provider,
        &"provideFileDecoration".into(),
        decorate.as_ref(),
    )
    .unwrap();
    decorate.forget();
    keep(&ctx, register_file_decoration_provider(&provider));

    let ping = {
        let (log, status) = (log.clone(), status.clone());
        Closure::<dyn FnMut()>::new(move || {
            let (log, status, changed) = (log.clone(), status.clone(), decorations_changed.clone());
            spawn_local(async move {
                match ask_agent("/ping?from=command").await {
                    Ok(reply) => {
                        log.info(&format!("command pedagog.ping: agent replied {reply}"));
                        status.set_text(&format!("$(check) Pedagog: {reply}"));
                        changed.fire(&JsValue::UNDEFINED);
                        log.info("command pedagog.ping: fired onDidChangeFileDecorations");
                    }
                    Err(e) => log.error(&format!("command pedagog.ping: {e}")),
                }
            });
        })
    };
    keep(
        &ctx,
        register_command("pedagog.ping", ping.as_ref().unchecked_ref()),
    );
    ping.forget();

    let resolve = {
        let (log, root) = (log.clone(), Uri::join_path(&ctx.extension_uri(), "webview"));
        Closure::<dyn FnMut(WebviewView)>::new(move |view: WebviewView| {
            log.info("resolveWebviewView: sidebar opened");
            resolve_sidebar(&view.webview(), &root, log.clone());
        })
    };
    let provider = Object::new();
    Reflect::set(&provider, &"resolveWebviewView".into(), resolve.as_ref()).unwrap();
    resolve.forget();
    keep(
        &ctx,
        register_webview_view_provider("pedagog.sidebar", &provider),
    );

    spawn_local(async move {
        match ask_agent("/ping?from=activate").await {
            Ok(reply) => {
                log.info(&format!("activate: agent replied {reply}"));
                status.set_text(&format!("$(clock) Pedagog: agent {reply}"));
            }
            Err(e) => log.error(&format!("activate: agent unreachable: {e}")),
        }
        if let Err(e) = execute_command("workbench.view.extension.pedagog").await {
            log.error(&format!("open sidebar: {e:?}"));
        }
        let picked =
            show_information_message("Pedagog (Rust): session started", "Ping agent").await;
        if picked.as_string().as_deref() == Some("Ping agent") {
            let _ = execute_command("pedagog.ping").await;
        }
    });
}

fn resolve_sidebar(webview: &Webview, root: &Uri, log: LogOutputChannel) {
    let roots = Array::of1(root);
    webview.set_options(&object(&[
        ("enableScripts", JsValue::TRUE),
        ("localResourceRoots", roots.into()),
    ]));
    let csp = webview.csp_source();
    let script = webview
        .as_webview_uri(&Uri::join_path(root, "pedagog_webview.js"))
        .to_string();
    // The nonce is fixed only because this is a spike.
    webview.set_html(&format!(
        r#"<!doctype html><html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src {csp} 'unsafe-inline'; script-src 'nonce-spike' {csp} 'wasm-unsafe-eval'; connect-src {csp};">
</head><body><script type="module" nonce="spike">import init from "{script}"; init();</script></body></html>"#
    ));

    let on_message = {
        let webview = webview.clone();
        Closure::<dyn FnMut(JsValue)>::new(move |message: JsValue| {
            let kind = Reflect::get(&message, &"type".into())
                .ok()
                .and_then(|v| v.as_string());
            log.info(&format!("webview message: {kind:?}"));
            let (webview, log) = (webview.clone(), log.clone());
            spawn_local(async move {
                let reply = ask_agent("/ping?from=webview").await.unwrap_or_else(|e| e);
                log.info(&format!("webview ping: agent replied {reply}"));
                webview.post_message(&object(&[("type", "pong".into()), ("text", reply.into())]));
            });
        })
    };
    webview.on_did_receive_message(on_message.as_ref().unchecked_ref());
    on_message.forget();
}

#[wasm_bindgen]
pub fn deactivate() {}
