//! WHERE KEYS ARE KEPT — the one choice about secrets the user makes here
//! (there is no default: nothing is stored until a mode is chosen).
//!
//! ```text
//!   <home>/user/keys/              0700
//!   ├── mode                       0600   "plain" | "secure"
//!   ├── refs.json                  0600   {store: {ref: host}} — the keys stored, NO values
//!   └── <store id>.yaml            0600   the PLAIN mode's values, one file per key store
//! ```
//!
//! The keys themselves live in the kernel's CREDENTIAL STORE (the
//! `credential_store` bundle, owner 2026-10-01): a value is a ref bound to one
//! host, written and read only with secret marks, never in a record, a row or
//! the environment. The mode decides that store's BACKEND ([`Mode::store`]):
//!
//! - PLAIN — one private file per key store, `keys/<store id>.yaml` (0600): no
//!   keychain, no prompts, readable by anything running as the user;
//! - SECURE — the platform keychain, one item per store and ref.
//!
//! Changing the mode with keys already stored is refused by the caller (the
//! values would stay behind in the old backend).

use std::path::PathBuf;

use serde_json::{json, Value};

use crate::{private, private_dirs, read_private, user_dir, write_private};

/// The keys dir under the home: `user/keys`.
pub fn keys_dir(home: &std::path::Path) -> PathBuf {
    user_dir(home).join("keys")
}

/// The keychain namespace the SECURE mode's items live under.
pub const KEYCHAIN_NAMESPACE: &str = "aisixteen.fantastic-tui";

/// The two modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// One private file, in the clear.
    Plain,
    /// The platform keychain.
    Secure,
}

impl Mode {
    /// Its name on disk and on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Mode::Plain => "plain",
            Mode::Secure => "secure",
        }
    }
    /// Parse a name.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "plain" => Some(Mode::Plain),
            "secure" => Some(Mode::Secure),
            _ => None,
        }
    }
    /// The record fields of credential store `store` for this mode, under `home`.
    pub fn store(self, home: &std::path::Path, store: &str) -> Value {
        match self {
            Mode::Plain => {
                json!({"backend": "file", "file": keys_dir(home).join(format!("{store}.yaml")).display().to_string()})
            }
            Mode::Secure => {
                json!({"backend": "keychain", "keychain_namespace": KEYCHAIN_NAMESPACE})
            }
        }
    }
}

/// The key-mode choice over the keys dir.
pub struct Secrets {
    home: Result<PathBuf, String>,
}

const MODE: &str = "mode";
/// The refs stored so far: `{ref: host}`, no values.
const REFS: &str = "refs.json";

fn msg(v: Value) -> String {
    let e = v
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("secrets: failed");
    match v.get("hint").and_then(Value::as_str) {
        Some(h) => format!("{e} — {h}"),
        None => e.to_string(),
    }
}

impl Secrets {
    /// `home`: the resolved home dir (or why there is none).
    pub fn new(home: Result<PathBuf, String>) -> Self {
        Self { home }
    }

    /// The home itself.
    pub fn home(&self) -> Result<PathBuf, String> {
        self.home.clone()
    }

    fn dir(&self) -> Result<PathBuf, String> {
        Ok(keys_dir(self.home.as_ref().map_err(Clone::clone)?))
    }

    /// The chosen mode, `None` until the user chooses one. Creates nothing.
    pub fn mode(&self) -> Result<Option<Mode>, String> {
        let dir = self.dir()?;
        if !dir.exists() {
            return Ok(None);
        }
        private(&dir, true).map_err(msg)?;
        Ok(read_private(&dir.join(MODE))
            .map_err(msg)?
            .and_then(|b| Mode::parse(&String::from_utf8_lossy(&b))))
    }

    /// Where the keys are, in the user's words — shown next to the mode.
    pub fn describe(&self, mode: Option<Mode>) -> String {
        let dir = self
            .dir()
            .map(|d| d.display().to_string())
            .unwrap_or_else(|e| e);
        match mode {
            None => crate::REFUSALS.text("not_chosen").to_string(),
            Some(Mode::Plain) => crate::REFUSALS.render("plain_text", &[("dir", &dir)]),
            Some(Mode::Secure) => {
                crate::REFUSALS.render("keychain", &[("namespace", KEYCHAIN_NAMESPACE)])
            }
        }
    }

    /// Every ref stored so far, by key store: `store → ref → host` — metadata only,
    /// so a new project's credential store knows the keys this home already holds in
    /// a store of that id. A value is kept per store, so a ref is remembered per store.
    /// A `refs.json` of any other shape is refused, naming the file.
    fn all_refs(&self) -> Result<serde_json::Map<String, Value>, String> {
        let dir = self.dir()?;
        if !dir.exists() {
            return Ok(serde_json::Map::new());
        }
        let Some(b) = read_private(&dir.join(REFS)).map_err(msg)? else {
            return Ok(serde_json::Map::new());
        };
        let v: Value = serde_json::from_slice(&b).map_err(|e| format!("secrets: {REFS}: {e}"))?;
        let Value::Object(all) = v else {
            return Err(crate::REFUSALS.render("refs_not_map", &[("refs", REFS)]));
        };
        for (store, refs) in &all {
            let ok = refs
                .as_object()
                .is_some_and(|m| m.values().all(Value::is_string));
            if !ok {
                return Err(crate::REFUSALS.render(
                    "refs_store_not_map",
                    &[("refs", REFS), ("store", &format!("{store:?}"))],
                ));
            }
        }
        Ok(all)
    }

    /// The refs stored so far in key store `store` (`ref → host`), sorted by ref.
    pub fn refs(&self, store: &str) -> Result<Vec<(String, String)>, String> {
        Ok(self
            .all_refs()?
            .get(store)
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .map(|(k, h)| (k.clone(), h.as_str().unwrap_or("").to_string()))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Every ref stored so far: `(store, ref, host)`, sorted by store, then ref.
    pub fn every_ref(&self) -> Result<Vec<(String, String, String)>, String> {
        let mut out = Vec::new();
        for (store, refs) in self.all_refs()? {
            for (r, h) in refs.as_object().into_iter().flatten() {
                out.push((
                    store.clone(),
                    r.clone(),
                    h.as_str().unwrap_or("").to_string(),
                ));
            }
        }
        Ok(out)
    }

    /// Remember that a key is stored in key store `store` under `r`, bound to `host`.
    pub fn remember_ref(&self, store: &str, r: &str, host: &str) -> Result<(), String> {
        let dir = self.dir()?;
        let mut all = self.all_refs()?;
        let refs = all.entry(store.to_string()).or_insert_with(|| json!({}));
        if let Some(m) = refs.as_object_mut() {
            m.insert(r.to_string(), json!(host));
        }
        let body = serde_json::to_vec_pretty(&Value::Object(all)).map_err(|e| e.to_string())?;
        write_private(&dir.join(REFS), &body).map_err(msg)
    }

    /// Record the mode. The home and each level down to the keys dir are created `0700`.
    pub fn set_mode(&self, to: Mode) -> Result<(), String> {
        let home = self.home.as_ref().map_err(Clone::clone)?;
        let dir = keys_dir(home);
        private_dirs(home, &dir).map_err(msg)?;
        write_private(&dir.join(MODE), to.name().as_bytes()).map_err(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn home() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "fc-secrets-{}-{}",
            std::process::id(),
            rand_suffix()
        ));
        let _ = fs::remove_dir_all(&d);
        d
    }

    /// Unique per call: the clock alone is not (macOS gives microseconds, and
    /// two tests can start inside one).
    fn rand_suffix() -> String {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!("{t}-{n}")
    }

    #[test]
    fn no_mode_until_chosen_and_choosing_creates_nothing_but_the_mode() {
        let h = home();
        let s = Secrets::new(Ok(h.clone()));
        assert_eq!(s.mode().unwrap(), None);
        assert!(!h.exists(), "reading the mode creates nothing");
        s.set_mode(Mode::Plain).unwrap();
        assert_eq!(s.mode().unwrap(), Some(Mode::Plain));
        s.set_mode(Mode::Secure).unwrap();
        assert_eq!(s.mode().unwrap(), Some(Mode::Secure));
        assert!(s.refs("cli_credentials").unwrap().is_empty());
        s.remember_ref("cli_credentials", "vllm/box:8000", "box:8000")
            .unwrap();
        assert_eq!(
            s.refs("cli_credentials").unwrap(),
            vec![("vllm/box:8000".to_string(), "box:8000".to_string())]
        );
        // a ref is remembered per store: the other store knows nothing of it
        assert!(s.refs("page_credentials").unwrap().is_empty());
        assert_eq!(
            s.every_ref().unwrap(),
            vec![(
                "cli_credentials".to_string(),
                "vllm/box:8000".to_string(),
                "box:8000".to_string()
            )]
        );
        // a refs file of another shape is refused, naming it
        fs::write(
            h.join("user/keys/refs.json"),
            br#"{"vllm/box:8000": "box:8000"}"#,
        )
        .unwrap();
        assert!(s.refs("cli_credentials").unwrap_err().contains("refs.json"));
        let _ = fs::remove_dir_all(&h);
    }

    #[test]
    fn keys_live_under_user_keys_every_level_private() {
        let h = home();
        Secrets::new(Ok(h.clone())).set_mode(Mode::Plain).unwrap();
        for d in ["", "user", "user/keys"] {
            assert_eq!(crate::sys::mode_of(&h.join(d)).unwrap(), 0o700, "{d}");
        }
        assert!(h.join("user/keys/mode").is_file());
        assert!(!h.join("secrets").exists(), "nothing at the old place");
        assert!(!h.join("agents").exists(), "nothing at the old place");
        let _ = fs::remove_dir_all(&h);
    }

    #[test]
    fn each_mode_names_its_credential_store_backend() {
        let h = PathBuf::from("/h");
        // `/h/user/keys/page_credentials.yaml`, in this OS's separators: one file per store
        let file = ["user", "keys", "page_credentials.yaml"]
            .iter()
            .fold(h.clone(), |p, c| p.join(c));
        assert_eq!(
            Mode::Plain.store(&h, "page_credentials"),
            json!({"backend": "file", "file": file.display().to_string()})
        );
        assert_ne!(
            Mode::Plain.store(&h, "cli_credentials"),
            Mode::Plain.store(&h, "page_credentials")
        );
        assert_eq!(
            Mode::Secure.store(&h, "page_credentials")["backend"],
            "keychain"
        );
    }
}
