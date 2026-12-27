//! THE COMMAND LINE:
//! `fantastic [canvas [--port N] [--host ADDR] | --headless [--port N] [--host ADDR]] [--statedir DIR] [--workdir DIR] [run COMMAND [ARGS…]]`.
//!
//! TWO FOLDERS: `--statedir DIR` is the kernel's state folder (default
//! `<workdir>/.fantastic`); `--workdir DIR` is where it works (default the current
//! folder; the root record keeps it, so a later start finds it again).
//!
//! A RECIPE is a word that names agents. It ADDS them to the kernel only if they
//! are missing — a recipe already applied adds nothing — and RUNS them. The
//! terminal UI is the default unless `canvas` or `--headless` is named; the
//! screen opens on the LAST recipe named. Every recipe works without `canvas` (the
//! terminal UI is then the only View). AI agents and their keys come from records
//! (yaml) and plain verbs; no recipe makes one.
//!
//! | recipe | adds (if missing) | shows |
//! |--------|-------------------|-------|
//! | `canvas` | `web` (the HTTP host), the canvas (`canvas_page`, `canvas_ws` + its helpers) | `web`, and serves the canvas |
//! | `run COMMAND [ARGS…]` | a terminal running exactly that command, from `$PATH`, as is (`kern/terminal`) — the user's own program at their discretion | the terminal (with `canvas`: a terminal cell) |
//!
//! `run` takes EVERY word after it (the command's own flags included).
//!
//! `canvas` IS HEADLESS (owner, 2026-10-15): no terminal UI — the browser is
//! its View — and the kernel's message stream goes to stdout. `--headless`: the
//! same with no canvas recipe (a recorded `web` host still listens: it is the core
//! listener, booted in every mode), and the main canvas's page URL it serves is printed at
//! start as `canvas` prints it (#1296). Both together are refused: `canvas` says it already.
//! `--port N` belongs to the `web` host: `canvas` or `--headless`; a new one overwrites the
//! recorded. A `web` with no recorded port (the first `canvas`, or one seeded without) picks a
//! free port and records it; later runs reuse it. With `--headless` and no `web` record the
//! flag has nothing to set and the boot is refused.
//! `--host ADDR` (the bind address, `127.0.0.1` unless named) belongs to the `web` host
//! the same way: it is recorded on `web`, and a container names `0.0.0.0` to
//! publish its port. A kernel already running here refuses every argument
//! (`run.rs`). `fantastic mcp` stays its own command (stdout is its protocol).

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recipe {
    Canvas,
    Run,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opts {
    pub recipes: Vec<Recipe>,
    pub port: Option<u16>,
    /// `--host ADDR`: the address the canvas's `web` binds (recorded like `port`).
    pub bind: Option<String>,
    pub headless: bool,
    /// `run COMMAND [ARGS…]`: the argv, as typed.
    pub run: Option<Vec<String>>,
    /// `--statedir DIR`: the state folder (default `<workdir>/.fantastic`).
    pub statedir: Option<PathBuf>,
    /// `--workdir DIR`: the work folder (default the current folder).
    pub workdir: Option<PathBuf>,
}

impl Opts {
    pub fn canvas(&self) -> bool {
        self.recipes.contains(&Recipe::Canvas)
    }

    /// What the screen opens on: the last recipe named.
    pub fn shows(&self) -> Option<Recipe> {
        self.recipes.last().copied()
    }
}

const USAGE: &str = "run `fantastic [canvas [--port N] [--host ADDR] | --headless [--port N] [--host ADDR]] [--statedir DIR] [--workdir DIR] [run COMMAND …]`, `fantastic mcp [--statedir DIR] [--workdir DIR]` or `fantastic send [--statedir DIR] <item>`";

/// `--port` (or `flag`): a port number 1..65535; the error names `flag` and the value.
pub fn port_of(v: &str, flag: &str) -> Result<u16, String> {
    v.parse::<u16>()
        .ok()
        .filter(|p| *p > 0)
        .ok_or_else(|| format!("{flag} must be 1..65535, got `{v}`"))
}

/// `--host`: an IP address literal (`127.0.0.1`, `0.0.0.0`, `::1`). A name is
/// refused: the Host guard compares the bind address, and a name would need its
/// own resolution to mean anything.
pub fn bind_of(v: &str) -> Result<String, String> {
    v.parse::<std::net::IpAddr>()
        .map(|_| v.to_string())
        .map_err(|_| format!("--host must be an IP address, got `{v}`"))
}

pub fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        recipes: Vec::new(),
        port: None,
        bind: None,
        headless: false,
        run: None,
        statedir: None,
        workdir: None,
    };
    let mut i = 0;
    let next = |i: &mut usize, what: &str| -> Result<String, String> {
        *i += 1;
        args.get(*i)
            .filter(|v| !v.is_empty())
            .cloned()
            .ok_or_else(|| what.to_string())
    };
    while i < args.len() {
        match args[i].as_str() {
            "--headless" => o.headless = true,
            "--port" => o.port = Some(port_of(&next(&mut i, "--port needs a number")?, "--port")?),
            "--host" => o.bind = Some(bind_of(&next(&mut i, "--host needs an IP address")?)?),
            "--statedir" => {
                o.statedir = Some(PathBuf::from(next(&mut i, "--statedir needs a folder")?))
            }
            "--workdir" => {
                o.workdir = Some(PathBuf::from(next(&mut i, "--workdir needs a folder")?))
            }
            "canvas" => push(&mut o.recipes, Recipe::Canvas),
            "run" => {
                push(&mut o.recipes, Recipe::Run);
                let argv: Vec<String> = args[i + 1..].to_vec();
                if argv.is_empty() {
                    return Err("`run` needs the command to run".into());
                }
                o.run = Some(argv);
                break;
            }
            other => return Err(format!("unknown `{other}` — {USAGE}")),
        }
        i += 1;
    }
    if o.headless && o.canvas() {
        return Err(
            "`canvas` runs headless already — run `fantastic canvas` (no --headless)".into(),
        );
    }
    // the canvas's View is the browser: no terminal UI, the stream on stdout
    o.headless |= o.canvas();
    // `o.headless` is true for `canvas` too (set above)
    if o.port.is_some() && !o.headless {
        return Err(
            "--port belongs to the `web` host: use it with the `canvas` recipe or with --headless"
                .into(),
        );
    }
    if o.bind.is_some() && !o.headless {
        return Err(
            "--host belongs to the `web` host: use it with the `canvas` recipe or with --headless"
                .into(),
        );
    }
    if o.headless && o.run.is_some() && !o.canvas() {
        return Err("`run` needs a View: the terminal UI (drop --headless) or the canvas".into());
    }
    Ok(o)
}

/// A recipe named twice runs once, at its LAST position (that is what shows).
fn push(v: &mut Vec<Recipe>, r: Recipe) {
    v.retain(|x| *x != r);
    v.push(r);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Opts, String> {
        parse(&s.split_whitespace().map(str::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn recipes_run_in_order_and_the_last_one_shows() {
        let o = p("canvas run htop").unwrap();
        assert_eq!(o.recipes, vec![Recipe::Canvas, Recipe::Run]);
        assert_eq!(o.shows(), Some(Recipe::Run));
        assert!(o.canvas() && o.headless, "the canvas runs headless");
        assert_eq!(p("canvas").unwrap().shows(), Some(Recipe::Canvas));
        assert_eq!(
            p("canvas canvas").unwrap().recipes,
            vec![Recipe::Canvas],
            "named twice runs once"
        );
    }

    #[test]
    fn the_terminal_is_the_default_and_tui_is_no_longer_a_word() {
        let o = p("").unwrap();
        assert!(o.recipes.is_empty() && !o.headless);
        assert!(p("tui").is_err());
    }

    #[test]
    fn port_belongs_to_canvas() {
        assert_eq!(p("canvas --port 8123").unwrap().port, Some(8123));
        assert!(p("canvas").unwrap().headless, "the canvas is headless");
        assert!(
            p("canvas").unwrap().port.is_none(),
            "no port: the first run picks one"
        );
        assert!(
            p("canvas --headless").is_err(),
            "canvas says headless already"
        );
        assert!(p("--headless canvas").is_err());
        let h = p("--headless").unwrap();
        assert!(
            h.headless && !h.canvas(),
            "--headless alone: no UI, no canvas"
        );
        assert!(p("ai --port 8123").is_err());
        assert!(p("canvas --port 0").is_err());
    }

    #[test]
    fn headless_takes_the_web_hosts_flags() {
        let o = p("--headless --port 8123 --host 127.0.0.1").unwrap();
        assert!(o.headless && !o.canvas());
        assert_eq!(o.port, Some(8123));
        assert_eq!(o.bind.as_deref(), Some("127.0.0.1"));
        assert!(p("--port 8123").is_err(), "neither canvas nor --headless");
        assert!(
            p("--host 127.0.0.1").is_err(),
            "neither canvas nor --headless"
        );
    }

    #[test]
    fn statedir_and_workdir_take_a_folder() {
        let o = p("--headless --statedir /s --workdir /w").unwrap();
        assert_eq!(o.statedir.as_deref(), Some(std::path::Path::new("/s")));
        assert_eq!(o.workdir.as_deref(), Some(std::path::Path::new("/w")));
        let c = p("canvas --workdir /w --statedir /s").unwrap();
        assert!(c.canvas());
        assert_eq!(c.statedir.as_deref(), Some(std::path::Path::new("/s")));
        assert_eq!(c.workdir.as_deref(), Some(std::path::Path::new("/w")));
        let n = p("").unwrap();
        assert!(n.statedir.is_none() && n.workdir.is_none());
    }

    #[test]
    fn a_flag_without_its_folder_is_refused() {
        assert_eq!(
            p("--headless --statedir").unwrap_err(),
            "--statedir needs a folder"
        );
        assert_eq!(
            p("--headless --workdir").unwrap_err(),
            "--workdir needs a folder"
        );
    }

    #[test]
    fn host_belongs_to_canvas_and_is_an_address() {
        assert_eq!(
            p("canvas --host 0.0.0.0").unwrap().bind.as_deref(),
            Some("0.0.0.0")
        );
        assert_eq!(
            p("canvas --port 8088 --host 0.0.0.0")
                .unwrap()
                .bind
                .as_deref(),
            Some("0.0.0.0")
        );
        assert_eq!(
            p("canvas --host ::1").unwrap().bind.as_deref(),
            Some("::1"),
            "an IPv6 literal"
        );
        assert!(
            p("canvas").unwrap().bind.is_none(),
            "no host: the web host's own default (loopback)"
        );
        assert!(p("--host 0.0.0.0").is_err(), "--host belongs to the canvas");
        assert!(p("canvas --host").is_err(), "--host needs an address");
        assert!(
            p("canvas --host localhost").is_err(),
            "a name is not an address"
        );
        assert!(p("canvas --host 0.0.0.0.1").is_err());
    }

    #[test]
    fn run_takes_every_word_after_it() {
        let o = p("run claude --resume x").unwrap();
        assert_eq!(
            o.run,
            Some(vec!["claude".into(), "--resume".into(), "x".into()])
        );
        assert_eq!(o.shows(), Some(Recipe::Run));
        assert_eq!(
            p("canvas run htop").unwrap().recipes,
            vec![Recipe::Canvas, Recipe::Run]
        );
        assert!(p("run").is_err());
        assert!(
            p("--headless run htop").is_err(),
            "headless with no canvas has no View for it"
        );
        assert!(
            p("canvas run htop").unwrap().headless,
            "a canvas terminal cell, no terminal UI"
        );
    }

    /// Each refused command line says what is wrong with it, not only that something is.
    #[test]
    fn a_refused_command_line_names_what_is_wrong() {
        for (line, why) in [
            ("canvas --port", "--port needs a number"),
            (
                "canvas --port 70000",
                "--port must be 1..65535, got `70000`",
            ),
            ("canvas --port x", "--port must be 1..65535, got `x`"),
            ("canvas --host", "--host needs an IP address"),
            (
                "canvas --host localhost",
                "--host must be an IP address, got `localhost`",
            ),
            ("--port 8123", "--port belongs to the `web` host"),
            ("--host 127.0.0.1", "--host belongs to the `web` host"),
            ("canvas --headless", "`canvas` runs headless already"),
            ("run", "`run` needs the command to run"),
            ("--headless run htop", "`run` needs a View"),
            ("canvas tui", "unknown `tui` — run `fantastic [canvas"),
        ] {
            let e = p(line).unwrap_err();
            assert!(e.starts_with(why), "{line}: {e}");
        }
        let empty = ["--statedir".to_string(), String::new()];
        assert_eq!(parse(&empty).unwrap_err(), "--statedir needs a folder");
    }
}
