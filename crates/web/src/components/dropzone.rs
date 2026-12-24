//! A drop zone: drop files (or a folder) on it, or click it, or press Enter
//! on it, to pick them. The one place pages take files from the person.

use leptos::prelude::*;

use super::icons::Icon;
use crate::upload::{Picked, from_drop, from_input};

/// What a drop zone takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Takes {
    /// One file (a CSV, an archive).
    OneFile,
    /// Any number of files, or a folder (by relative paths).
    FilesOrFolder,
}

/// A dashed area that takes files by drag and drop or by the file picker.
/// The whole area opens the picker; the buttons inside name the choices.
#[component]
pub fn Dropzone(
    /// "Drop your files or folder here".
    #[prop(into)]
    title: String,
    /// The second line, e.g. "or one .zip / .tar.gz archive".
    #[prop(optional, into)]
    hint: Option<String>,
    takes: Takes,
    /// The file picker's filter, e.g. ".csv,text/csv".
    #[prop(optional, into)]
    accept: Option<String>,
    /// The file button's words ("Choose files", "Choose archive", …).
    #[prop(optional, into)]
    files_label: Option<String>,
    /// Less padding, for popups.
    #[prop(optional)]
    compact: bool,
    /// What was picked or dropped (never empty).
    on_files: Callback<Vec<Picked>>,
) -> impl IntoView {
    let over = RwSignal::new(false);
    let file_input = NodeRef::<leptos::html::Input>::new();
    let folder_input = NodeRef::<leptos::html::Input>::new();
    // Not an attribute leptos knows.
    Effect::new(move || {
        if let Some(i) = folder_input.get() {
            let _ = i.set_attribute("webkitdirectory", "");
        }
    });
    let deliver = move |picked: Vec<Picked>| {
        let picked = if takes == Takes::OneFile {
            picked.into_iter().take(1).collect()
        } else {
            picked
        };
        if !picked.is_empty() {
            on_files.run(picked);
        }
    };
    let from = move |input: NodeRef<leptos::html::Input>| {
        if let Some(i) = input.get_untracked() {
            deliver(from_input(&i));
            i.set_value("");
        }
    };
    let open = move |input: NodeRef<leptos::html::Input>| {
        if let Some(i) = input.get_untracked() {
            i.click();
        }
    };
    let files_label = files_label.unwrap_or_else(|| {
        match takes {
            Takes::OneFile => "Choose file",
            _ => "Choose files",
        }
        .to_owned()
    });
    let folder = takes == Takes::FilesOrFolder;
    view! {
        <div class=move || format!("drop{}{}", if over.get() { " is-over" } else { "" }, if compact { " drop-compact" } else { "" })
            role="button" tabindex="0" aria-label=title.clone()
            on:click=move |_| open(file_input)
            on:keydown=move |e: web_sys::KeyboardEvent| {
                if e.key() == "Enter" || e.key() == " " {
                    e.prevent_default();
                    open(file_input);
                }
            }
            on:dragover=move |e: web_sys::DragEvent| { e.prevent_default(); over.set(true); }
            on:dragleave=move |_| over.set(false)
            on:drop=move |e: web_sys::DragEvent| {
                e.prevent_default();
                over.set(false);
                leptos::task::spawn_local(async move { deliver(from_drop(&e).await); });
            }>
            <span class="dz-ic" aria-hidden="true"><Icon name="upload"/></span>
            <span class="strong">{title.clone()}</span>
            {hint.map(|h| view! { <span class="small muted">{h}</span> })}
            <div class="row g-2" style="justify-content: center">
                <button class="btn btn-sm" type="button" tabindex="-1"
                    on:click=move |e| { e.stop_propagation(); open(file_input); }>{files_label}</button>
                {folder.then(|| view! {
                    <button class="btn btn-sm" type="button" tabindex="-1"
                        on:click=move |e| { e.stop_propagation(); open(folder_input); }>"Choose folder"</button>
                })}
            </div>
            <input type="file" multiple=takes != Takes::OneFile accept=accept class="sr-only" tabindex="-1" aria-hidden="true"
                node_ref=file_input on:click=move |e| e.stop_propagation() on:change=move |_| from(file_input)/>
            {folder.then(|| view! {
                <input type="file" multiple class="sr-only" tabindex="-1" aria-hidden="true"
                    node_ref=folder_input on:click=move |e| e.stop_propagation() on:change=move |_| from(folder_input)/>
            })}
        </div>
    }
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod browser {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    use super::*;
    use crate::testing::{all, mount, text};

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    fn it_names_its_choices_and_opens_the_picker_from_anywhere() {
        let page = mount(|| {
            view! {
                <Dropzone title="Drop your files or folder here" hint="or one .zip archive"
                    takes=Takes::FilesOrFolder on_files=Callback::new(|_: Vec<Picked>| {})/>
            }
        });
        assert_eq!(text(&page, ".strong"), "Drop your files or folder here");
        let buttons: Vec<String> = all(&page, "button")
            .iter()
            .map(|b| b.text_content().unwrap_or_default())
            .collect();
        assert_eq!(buttons, ["Choose files", "Choose folder"]);
        let zone: web_sys::HtmlElement = all(&page, ".drop")[0].clone().unchecked_into();
        assert_eq!(zone.get_attribute("role").as_deref(), Some("button"));
        assert_eq!(zone.get_attribute("tabindex").as_deref(), Some("0"));
        let inputs = all(&page, "input[type=file]");
        assert_eq!(inputs.len(), 2, "files and a folder");
        assert!(inputs[1].has_attribute("webkitdirectory") || inputs[1].has_attribute("multiple"));
    }

    #[wasm_bindgen_test]
    fn one_file_offers_one_button_and_no_folder() {
        let page = mount(|| {
            view! {
                <Dropzone title="Drop the roster here" hint="a .csv file" takes=Takes::OneFile accept=".csv,text/csv"
                    on_files=Callback::new(|_: Vec<Picked>| {})/>
            }
        });
        let buttons = all(&page, "button");
        assert_eq!(buttons.len(), 1);
        assert_eq!(buttons[0].text_content().unwrap_or_default(), "Choose file");
        let inputs = all(&page, "input[type=file]");
        assert_eq!(inputs.len(), 1);
        assert!(!inputs[0].has_attribute("multiple"));
        assert_eq!(
            inputs[0].get_attribute("accept").as_deref(),
            Some(".csv,text/csv")
        );
    }
}
