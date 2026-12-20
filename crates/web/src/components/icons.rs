//! Line icons (24×24, drawn with currentColor), for icon-only buttons.

use leptos::prelude::*;

fn path(name: &str) -> &'static str {
    match name {
        "check" => "m5 12 5 5 9-10",
        "x" => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM9 9l6 6M15 9l-6 6",
        "refresh" => {
            "M20 11a8 8 0 0 0-14.6-4.5L4 8M4 4v4h4M4 13a8 8 0 0 0 14.6 4.5L20 16M20 20v-4h-4"
        }
        "calendar" => {
            "M5 5h14a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1zM4 10h16M8 3v4M16 3v4"
        }
        "clock" => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 7v5l3 2",
        "pause" => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM10 9v6M14 9v6",
        "bell" => "M6 9a6 6 0 1 1 12 0c0 6 2.5 8 2.5 8h-17S6 15 6 9M10 20.5h4",
        "history" => "M3 12a9 9 0 1 0 3-6.7L3 8M3 3v5h5M12 8v4l3 2",
        "alert" => "M12 3 2 20h20L12 3zM12 10v4M12 17.5v.01",
        "chev" => "m9 6 6 6-6 6",
        "download" => "M12 4v12M7 11l5 5 5-5M4 20h16",
        "upload" => "M12 16V4M7 9l5-5 5 5M4 20h16",
        "table" => {
            "M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM3 10h18M9 4v16"
        }
        "usercheck" => "M9 4a4 4 0 1 0 0 8 4 4 0 0 0 0-8zM2 21a7 7 0 0 1 14 0M16 11l2 2 4-4",
        "send" => "M22 2 11 13M22 2l-7 20-4-9-9-4z",
        "inbox" => "M3 13h5l2 3h4l2-3h5M5 5h14l2 8v6H3v-6z",
        "open" => "M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5",
        "eye" => {
            "M2.5 12S6 5 12 5s9.5 7 9.5 7-3.5 7-9.5 7-9.5-7-9.5-7zM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z"
        }
        "eyeoff" => {
            "M3 3l18 18M10.6 5.1A10 10 0 0 1 12 5c6 0 9.5 7 9.5 7a17 17 0 0 1-2.6 3.4M6.3 6.3A17 17 0 0 0 2.5 12S6 19 12 19a9.6 9.6 0 0 0 4.2-1"
        }
        "late" => {
            "M9.5 3a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13zM9.5 6.5v3l2 1.5M18 12.5l-5 9h10zM18 15.8v2.4M18 20v.01"
        }
        "filter" => "M3 5h18l-7 8v6l-4 2v-8z",
        "star" => "M12 3l2.7 5.6 6.1.9-4.4 4.3 1 6.1-5.4-2.9-5.4 2.9 1-6.1L3.2 9.5l6.1-.9z",
        "pin" => "M9 4h6l-1 6 3 3H7l3-3zM12 13v8",
        "undo" => "M9 14L4 9l5-5M4 9h10a6 6 0 0 1 0 12h-3",
        "files" => "M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8zM14 3v5h5",
        "user" => "M12 12a4 4 0 1 0 0-8a4 4 0 0 0 0 8zM4 21a8 8 0 0 1 16 0",
        "terminal" => "M4 17l6-5-6-5M12 19h8",
        "expand" => "M7 15l5 5 5-5M7 9l5-5 5 5",
        "collapse" => "M7 20l5-5 5 5M7 4l5 5 5-5",
        "search" => "M10.5 17a6.5 6.5 0 1 0 0-13a6.5 6.5 0 0 0 0 13zM20 20l-4.8-4.8",
        "sort" => "M7 4v16M3 16l4 4 4-4M17 20V4M13 8l4-4 4 4",
        "gauge" => "M4 18a9 9 0 1 1 16 0M12 14l4-5",
        "lock" => {
            "M7 11V8a5 5 0 0 1 10 0v3M6 11h12a1 1 0 0 1 1 1v8a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1v-8a1 1 0 0 1 1-1z"
        }
        "info" => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 11v5M12 8v.01",
        "layers" => "m12 3 9 5-9 5-9-5zM3 13l9 5 9-5",
        "rows" => "M4 6h16M4 12h16M4 18h16",
        "down" => "M12 4v16M6 14l6 6 6-6",
        "up" => "M12 20V4M6 10l6-6 6 6",
        _ => "",
    }
}

/// An icon by name; `small` for 12px (in badges and text).
#[component]
pub fn Icon(name: &'static str, #[prop(optional)] small: bool) -> impl IntoView {
    view! {
        <svg class=if small { "i i-xs" } else { "i i-sm" } viewBox="0 0 24 24" aria-hidden="true">
            <path d=path(name)/>
        </svg>
    }
}
