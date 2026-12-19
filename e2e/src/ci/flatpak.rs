//! `fantastic-e2e flatpak-sources <Cargo.lock> -o <out.json>`: the vendored sources of the
//! Flatpak manifest (#82), from a lockfile: one crate archive (with its sha256) and one
//! `.cargo-checksum.json` per registry crate, and the `cargo/config` that points cargo at
//! the vendor dir. The same JSON format flatpak-builder takes (what flatpak-cargo-generator
//! wrote). A git source is refused: neither lockfile has one.

use serde_json::{json, Value};

/// The sources list of a lockfile's text.
///
/// # Errors
/// A registry package without a checksum, or a git source.
pub fn sources(lock: &str) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for block in lock.split("[[package]]").skip(1) {
        let get = |k: &str| {
            block
                .lines()
                .find_map(|l| {
                    l.strip_prefix(&format!("{k} = \""))
                        .and_then(|v| v.strip_suffix('"'))
                })
                .map(str::to_string)
        };
        let (Some(name), Some(version)) = (get("name"), get("version")) else {
            continue;
        };
        let Some(source) = get("source") else {
            continue;
        }; // a workspace member
        if source.starts_with("git+") {
            return Err(format!(
                "{name} {version}: git sources are not supported ({source})"
            ));
        }
        if source != "registry+https://github.com/rust-lang/crates.io-index" {
            return Err(format!("{name} {version}: unknown source {source}"));
        }
        let sum = get("checksum")
            .ok_or_else(|| format!("{name} {version}: no checksum in the lockfile"))?;
        let dest = format!("cargo/vendor/{name}-{version}");
        out.push(json!({"type": "archive", "archive-type": "tar-gzip",
            "url": format!("https://static.crates.io/crates/{name}/{name}-{version}.crate"), "sha256": sum, "dest": dest}));
        out.push(json!({"type": "inline", "contents": format!("{{\"package\": \"{sum}\", \"files\": {{}}}}"),
            "dest": dest, "dest-filename": ".cargo-checksum.json"}));
    }
    out.push(json!({"type": "inline", "contents": "[source.vendored-sources]\ndirectory = \"cargo/vendor\"\n\n[source.crates-io]\nreplace-with = \"vendored-sources\"\n",
        "dest": "cargo", "dest-filename": "config"}));
    Ok(out)
}

/// The list as the file holds it: four-space indent.
///
/// # Panics
/// Never: a JSON value always serializes.
#[must_use]
pub fn render(list: &[Value]) -> String {
    use serde::Serialize;
    let mut buf = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(
        &mut buf,
        serde_json::ser::PrettyFormatter::with_indent(b"    "),
    );
    list.serialize(&mut ser).expect("json");
    String::from_utf8(buf).expect("utf8")
}

/// `fantastic-e2e flatpak-sources <Cargo.lock> -o <out.json>`.
#[must_use]
pub fn main(argv: &[String]) -> i32 {
    let (Some(lock), Some("-o"), Some(out)) =
        (argv.first(), argv.get(1).map(String::as_str), argv.get(2))
    else {
        eprintln!("usage: flatpak-sources <Cargo.lock> -o <out.json>");
        return 2;
    };
    let text = match std::fs::read_to_string(lock) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("flatpak-sources: {lock}: {e}");
            return 2;
        }
    };
    match sources(&text) {
        Ok(l) => match std::fs::write(out, render(&l)) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("flatpak-sources: {out}: {e}");
                1
            }
        },
        Err(e) => {
            eprintln!("flatpak-sources: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCK: &str = "version = 4\n\n[[package]]\nname = \"mine\"\nversion = \"0.1.0\"\ndependencies = [\"ahash\"]\n\n[[package]]\nname = \"ahash\"\nversion = \"0.8.12\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"5a15f179cd60c4584b8a8c596927aadc462e27f2ca70c04e0071964a73ba7a75\"\n";

    #[test]
    fn a_small_lock_gives_archive_checksum_and_config() {
        let l = sources(LOCK).unwrap();
        assert_eq!(l.len(), 3, "the workspace member is skipped");
        assert_eq!(
            l[0],
            json!({"type": "archive", "archive-type": "tar-gzip", "url": "https://static.crates.io/crates/ahash/ahash-0.8.12.crate", "sha256": "5a15f179cd60c4584b8a8c596927aadc462e27f2ca70c04e0071964a73ba7a75", "dest": "cargo/vendor/ahash-0.8.12"})
        );
        assert_eq!(l[1]["contents"], "{\"package\": \"5a15f179cd60c4584b8a8c596927aadc462e27f2ca70c04e0071964a73ba7a75\", \"files\": {}}");
        assert_eq!(l[2]["dest-filename"], "config");
        assert!(render(&l).starts_with("[\n    {\n        \"type\": \"archive\""));
    }

    #[test]
    fn git_and_checksumless_sources_are_refused() {
        assert!(sources(
            "[[package]]\nname = \"g\"\nversion = \"1\"\nsource = \"git+https://x/y#abc\"\n"
        )
        .is_err());
        assert!(sources("[[package]]\nname = \"g\"\nversion = \"1\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n").is_err());
    }

    #[test]
    fn the_checked_in_sources_are_what_the_lockfiles_give() {
        let root = crate::repo_root();
        for (lock, json) in [
            ("src/Cargo.lock", "cargo-sources-cli.json"),
            ("src/app/Cargo.lock", "cargo-sources.json"),
        ] {
            let got = render(&sources(&std::fs::read_to_string(root.join(lock)).unwrap()).unwrap());
            let want = std::fs::read_to_string(root.join("packaging/flatpak").join(json)).unwrap();
            assert_eq!(got.trim_end(), want.trim_end(), "{json}");
        }
    }
}
