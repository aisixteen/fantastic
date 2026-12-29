//! The DEV SURFACE shared by E55 (an AI builds it) and E56 (a reference one): a tiny
//! project with a build step and a static server, the exec agent that may run exactly
//! those. Both score it with the driver's reactive check (`Ui::reactive_check`).

use serde_json::{json, Value};
use std::path::Path;

/// The interpreter a test PROGRAM runs under, by absolute path ([`crate::pyexec`] owns it).
///
/// # Panics
/// When there is no python on the `PATH`.
#[must_use]
pub fn py() -> String {
    crate::pyexec::python()
        .expect("a python on the PATH")
        .to_string_lossy()
        .into_owned()
}

/// The build step's program.
pub const BUILD_PY: &str = "import pathlib
title = pathlib.Path(\"app/title.txt\").read_text()
pathlib.Path(\"dist\").mkdir(exist_ok=True)
pathlib.Path(\"dist/index.html\").write_text(f'<h1 id=\"t\">{title}</h1>')
print(f\"built: {title}\", flush=True)
";

/// The static server: `dist` on loopback. Not `-m http.server`: its bind reverse-resolves
/// the address (`socket.getfqdn`) before it says it listens, and a CI resolver stalled
/// that past the check's wait (macOS runners).
pub const SERVE_PY: &str = "import functools, http.server, socketserver, sys
class Server(http.server.ThreadingHTTPServer):
    def server_bind(self):
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = \"127.0.0.1\", self.server_address[1]
port = int(sys.argv[1])
handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=\"dist\")
with Server((\"127.0.0.1\", port), handler) as httpd:
    print(f\"Serving HTTP on 127.0.0.1 port {port}\", flush=True)
    httpd.serve_forever()
";

/// The build step: `PY build.py`.
#[must_use]
pub fn build_argv() -> Vec<String> {
    vec![py(), "build.py".into()]
}

/// The static server on `port`, serving `dist` on loopback — its "Serving HTTP" line
/// reaches the run log the moment it listens.
#[must_use]
pub fn run_argv(port: u16) -> Vec<String> {
    vec![py(), "-u".into(), "serve.py".into(), port.to_string()]
}

/// The argv as one shell line, each word quoted as [`crate::kernel_fx::pyexec::shlex_quote`] does.
#[must_use]
pub fn shlex_join(argv: &[String]) -> String {
    argv.iter()
        .map(|a| crate::kernel_fx::pyexec::shlex_quote(a))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Regex escape: only the characters a regex can read as special are backslashed.
#[must_use]
pub fn re_escape(s: &str) -> String {
    s.chars()
        .map(|c| {
            if "()[]{}?*+-|^$\\.&~# \t\n\r\x0b\x0c".contains(c) {
                format!("\\{c}")
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// The project: `app/title.txt`, `build.py`, `serve.py`.
///
/// # Errors
/// A file cannot be written.
pub fn write_project(proj: &Path, title: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(proj.join("app"))?;
    std::fs::write(proj.join("app").join("title.txt"), title)?;
    std::fs::write(proj.join("build.py"), BUILD_PY)?;
    std::fs::write(proj.join("serve.py"), SERVE_PY)
}

/// `dev`: exactly the build step and the static server on `port`. A model drives it (E55), so it
/// gets the names it needs and no key of the run (#1286).
#[must_use]
pub fn exec_record(port: u16) -> Value {
    let allowed: Vec<String> = [build_argv(), run_argv(port)]
        .iter()
        .map(|a| format!("^{}$", re_escape(&shlex_join(a))))
        .collect();
    json!({"id": "dev", "handler_module": "exec_bridge.tools", "parent_id": "canvas_root", "allowed": allowed, "cwd": ".", "inherit_env": ["PATH", "HOME"]})
}

#[cfg(test)]
mod tests {
    use super::*;
    use regex::Regex;

    #[test]
    fn the_exec_record_allows_exactly_the_two_steps() {
        let r = exec_record(4321);
        let allowed = r["allowed"].as_array().unwrap();
        assert_eq!(allowed.len(), 2);
        let (b, s) = (allowed[0].as_str().unwrap(), allowed[1].as_str().unwrap());
        assert!(b.starts_with('^') && b.ends_with("build\\.py$"), "{b}");
        assert!(
            s.ends_with("serve\\.py 4321$") || s.contains("serve\\.py\\ 4321"),
            "{s}"
        );
        let re = Regex::new(b).unwrap();
        assert!(re.is_match(&shlex_join(&build_argv())));
        assert!(!re.is_match("rm -rf /"));
    }

    #[test]
    fn shlex_join_quotes_only_what_a_shell_reads() {
        assert_eq!(
            shlex_join(&["a".into(), "b c".into(), "it's".into(), String::new()]),
            "a 'b c' 'it'\"'\"'s' ''"
        );
        assert_eq!(re_escape("a b.c_"), "a\\ b\\.c_");
    }

    #[test]
    fn the_project_has_its_three_files() {
        let d = crate::oslayer::mkdtemp("e2e-unit-dev-").unwrap();
        write_project(&d, "Hello v1").unwrap();
        assert_eq!(
            std::fs::read_to_string(d.join("app/title.txt")).unwrap(),
            "Hello v1"
        );
        assert!(std::fs::read_to_string(d.join("build.py"))
            .unwrap()
            .starts_with("import pathlib\n"));
        assert!(std::fs::read_to_string(d.join("serve.py"))
            .unwrap()
            .contains("serve_forever()"));
        let _ = std::fs::remove_dir_all(d);
    }
}
