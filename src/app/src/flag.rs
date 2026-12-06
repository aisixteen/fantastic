//! THE SHELL'S FLAG: the initialization script that sets
//! `globalThis.__FANTASTIC_SHELL__` before any page script runs (read by the
//! page's `shell.ts`, `readShell()`). Pure.
//!
//! It runs in EVERY frame (`initialization_script_for_all_frames`): a renderer
//! may frame a page of its own, and Tauri's main-frame-only script reached
//! subframes on Windows alone.

/// The script for `os`, `webview` and `backdrop` (`native` | `web`).
pub fn script(os: &str, webview: &str, backdrop: &str) -> String {
    let j = |s: &str| serde_json::to_string(s).expect("a string serializes");
    format!(
        "Object.defineProperty(globalThis, \"__FANTASTIC_SHELL__\", {{ value: Object.freeze({{\n    name: {}, os: {}, webview: {}, backdrop: {},\n  }}), writable: false, configurable: false }});\n",
        j("tauri"),
        j(os),
        j(webview),
        j(backdrop),
    )
}

#[cfg(test)]
mod tests {
    use super::script;

    #[test]
    fn the_four_fields_with_valid_values() {
        for (os, webview) in [
            ("macos", "wkwebview"),
            ("windows", "webview2"),
            ("linux", "webkitgtk"),
        ] {
            for backdrop in ["native", "web"] {
                let s = script(os, webview, backdrop);
                assert!(
                    s.starts_with("Object.defineProperty(globalThis, \"__FANTASTIC_SHELL__\""),
                    "{s}"
                );
                assert!(s.contains("name: \"tauri\""), "{s}");
                assert!(s.contains(&format!("os: \"{os}\"")), "{s}");
                assert!(s.contains(&format!("webview: \"{webview}\"")), "{s}");
                assert!(s.contains(&format!("backdrop: \"{backdrop}\"")), "{s}");
                assert!(s.contains("Object.freeze("), "{s}");
                assert!(s.contains("writable: false, configurable: false"), "{s}");
            }
        }
    }

    #[test]
    fn values_are_json_escaped() {
        let s = script("a\"b", "c\\d", "e\n");
        assert!(s.contains(r#"os: "a\"b""#), "{s}");
        assert!(s.contains(r#"webview: "c\\d""#), "{s}");
        assert!(s.contains(r#"backdrop: "e\n""#), "{s}");
    }
}
