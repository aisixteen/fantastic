//! What the terminal and chrome probes of wave 5b share (#779): the raw-tty guest
//! preamble, a terminal cell — an exec agent placed on the canvas — and its program.

use serde_json::{json, Value};

use super::rig::py_job;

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

/// A terminal cell running `script`: the exec agent `id`'s record to seed on the canvas
/// ([`super::rig::Rig::init`] / [`super::rig::Rig::seed`]; its `geometry` `[x, y, w, h]`
/// becomes the create's `meta`), allowed to run exactly the interpreter on `script`, and
/// that program's argv. The page starts nothing it did not place: start the program with
/// [`start_payload`] (operator) once the agent is up; the page attaches to the live job.
#[must_use]
pub fn term_cell(id: &str, script: &str, geometry: [i64; 4]) -> (Value, Vec<String>) {
    let (argv, allowed) = py_job(&[script]);
    let rec = json!({"id": id, "handler_module": "exec_bridge.tools", "cwd": ".", "inherit_env": ["*"], "shell": "login", "allowed": [allowed],
        "x": geometry[0], "y": geometry[1], "w": geometry[2], "h": geometry[3]});
    (rec, argv)
}

/// The exec agent's `start` of `argv` on a terminal of `cols` x `rows` (the page resizes it on attach).
#[must_use]
pub fn start_payload(argv: &[String], cols: u16, rows: u16) -> Value {
    json!({"type": "start", "command": argv.first().cloned().unwrap_or_default(), "args": argv.iter().skip(1).cloned().collect::<Vec<_>>(), "pty": {"cols": cols, "rows": rows}})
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
    fn a_terminal_cell_is_an_exec_agent_allowed_its_program() {
        let (rec, argv) = term_cell("c", "x.py", [1, 2, 3, 4]);
        assert_eq!(rec["handler_module"], "exec_bridge.tools");
        assert_eq!((rec["x"].clone(), rec["h"].clone()), (json!(1), json!(4)));
        let line = rec["allowed"][0].as_str().unwrap();
        assert!(line.starts_with('^') && line.ends_with("x\\.py$"), "{line}");
        assert_eq!(argv.len(), 2);
        let st = start_payload(&argv, 80, 24);
        assert_eq!(st["command"], json!(argv[0]));
        assert_eq!(st["args"], json!(["x.py"]));
        assert_eq!(st["pty"], json!({"cols": 80, "rows": 24}));
    }
}
