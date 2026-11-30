//! What the terminal and chrome probes of wave 5b share (#779): the raw-tty guest
//! preamble, a terminal cell with its exec host.

use serde_json::{json, Value};

use super::rig::{py_job, FOLDER};

/// Python source a probe's PTY guest program starts with: its terminal (fd 0) in RAW
/// mode — every key and mouse report reaches `os.read(0, n)` as the bytes the terminal
/// sent, no line editing, no echo. POSIX: `tty.setraw`. Windows: the console's VT input
/// mode alone, so ConPTY hands the terminal's VT bytes through.
#[must_use]
pub fn raw_tty_py() -> &'static str {
    if cfg!(windows) {
        "import ctypes, msvcrt\nctypes.windll.kernel32.SetConsoleMode(msvcrt.get_osfhandle(0), 0x0200)\n"
    } else {
        "import tty\ntty.setraw(0)\n"
    }
}

/// The verbs a terminal cell may call on its exec bridge.
pub const TERM_VERBS: [&str; 7] = ["watch", "status", "start", "write", "ack", "resize", "output"];

/// The terminal cell record running `script`, and its exec-bridge host record under [`FOLDER`].
#[must_use]
pub fn term_cell(cell: &str, backend: &str, script: &str, geometry: [i64; 4]) -> (Value, Vec<(String, Value)>) {
    let (argv, allowed) = py_job(&[script]);
    let cell_rec = json!({"id": cell, "handler_module": "terminal_view.ts", "backend_id": backend, "owns_backend": false,
        "command": argv, "can_call": {"$self": "*", backend: TERM_VERBS}, "callable_by": {"$self": "*"},
        "x": geometry[0], "y": geometry[1], "width": geometry[2], "height": geometry[3]});
    let host = json!({"id": backend, "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login", "allowed": [allowed],
        "can_call": {"$self": "*"}, "callable_by": {"$self": "*", "mcp": ["*"], "user": ["*"], "canvas_root": ["*"], "canvas_ws": ["watch"]}});
    (cell_rec, vec![(FOLDER.to_string(), host)])
}

/// The terminal's first `n` lines (or all, `None`) as xterm's own buffer holds them, for the failure evidence.
#[must_use]
pub fn screen_head(cell: &str, lines: usize) -> String {
    format!(
        "(()=>{{const f=document.querySelector({}); const t=f&&f.xterm; if(!t) return null; const b=t.buffer.active; let s=''; for(let i=0;i<Math.min(b.length,{lines});i++){{const l=b.getLine(i); if(l) s+=l.translateToString(true)+'\\n';}} return s;}})()",
        serde_json::to_string(&format!(".agent-frame[data-id=\"{cell}\"] .frame-body")).unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_cell_and_its_host_agree_on_the_backend() {
        let (cell, hosts) = term_cell("c", "b", "x.py", [1, 2, 3, 4]);
        assert_eq!(cell["backend_id"], hosts[0].1["id"]);
        assert_eq!(cell["can_call"]["b"].as_array().unwrap().len(), 7);
        assert_eq!(hosts[0].0, FOLDER);
    }
}
