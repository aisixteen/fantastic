//! THE COMMAND LINE:
//! `fantastic [canvas [--port N] [--host ADDR] | --headless [--port N] [--host ADDR]] [--statedir DIR] [--workdir DIR] [ai [BACKEND FLAGS…]] [run COMMAND [ARGS…]]`.
//!
//! TWO FOLDERS: `--statedir DIR` is the kernel's state folder (default
//! `<workdir>/.fantastic`); `--workdir DIR` is where it works (default the current
//! folder; the root record keeps it, so a later start finds it again).
//!
//! A RECIPE is a word that names agents. It ADDS them to the kernel only if they
//! are missing — a recipe already applied adds nothing — and RUNS them. The
//! terminal UI is the default unless `canvas` or `--headless` is named; the
//! screen opens on the LAST recipe named (`fantastic ai vllm -p 1 run htop`
//! runs both and shows the terminal). Every recipe works without `canvas` (the
//! terminal UI is then the only View).
//!
//! | recipe | adds (if missing) | shows |
//! |--------|-------------------|-------|
//! | `canvas` | `web` (the HTTP host), the canvas (`canvas_page`, `canvas_ws` + its helpers) | `web`, and serves the canvas |
//! | `ai` | with a BACKEND: the chat the root holds (found by its bundle, else `ai`, made) on it (`fantastic-setup/root_ai`) — made, re-pointed, or switched to a new backend | that chat, composer focused; with none, the set-up page |
//! | `run COMMAND [ARGS…]` | a terminal running exactly that command, from `$PATH`, as is (`kern/terminal`) — the user's own program at their discretion | the terminal (with `canvas`: a terminal cell) |
//!
//! `ai` BACKENDS (the word names the server it talks to):
//! - `vllm -p PORT [--host H] [--kv-overflow evict|reject]` — the rest is read from the server
//! - `ollama -p PORT [--host H]` — the rest is read from the server
//! - `openai --model M --endpoint URL` — any OpenAI-compatible `/chat/completions` server (`openai_backend`, raw text); both named
//! - `responses --model M [--endpoint URL]` — the endpoint is OpenAI's Responses API unless named; the key is the one stored for it
//! - `anthropic --model M [--endpoint URL]` — the endpoint is Anthropic's Messages API unless named; a stored key is used when there is one
//!
//! `--host` is `127.0.0.1` and `--kv-overflow` `evict` unless named. `run` takes
//! EVERY word after it (the command's own flags included).
//!
//! `canvas` IS HEADLESS (owner, 2026-10-15): no terminal UI — the browser is
//! its View — and the kernel's message stream goes to stdout. `--headless`: the
//! same with no canvas recipe (a recorded `web` host still listens: it is the core
//! listener, booted in every mode). Both together are refused: `canvas` says it already.
//! `--port N` belongs to the `web` host: `canvas` or `--headless`; a new one overwrites the
//! recorded. A `web` with no recorded port (the first `canvas`, or one seeded without) picks a
//! free port and records it; later runs reuse it. With `--headless` and no `web` record the
//! flag has nothing to set and the boot is refused.
//! `--host ADDR` (the bind address, `127.0.0.1` unless named) belongs to the `web` host
//! the same way: it is recorded on `web`, and a container names `0.0.0.0` to
//! publish its port. A kernel already running here refuses every argument
//! (`run.rs`). `fantastic mcp` stays its own command (stdout is its protocol).

use std::path::PathBuf;

use fantastic_setup::root_ai::Backend;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recipe {
    Canvas,
    Ai,
    Run,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opts {
    pub recipes: Vec<Recipe>,
    pub port: Option<u16>,
    /// `--host ADDR`: the address the canvas's `web` binds (recorded like `port`).
    pub bind: Option<String>,
    pub headless: bool,
    /// `ai BACKEND …`: the backend a chat is pointed at.
    pub ai: Option<Backend>,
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

const USAGE: &str = "run `fantastic [canvas [--port N] [--host ADDR] | --headless [--port N] [--host ADDR]] [--statedir DIR] [--workdir DIR] [ai [vllm|ollama|openai|responses|anthropic …]] [run COMMAND …]`, `fantastic mcp [--statedir DIR] [--workdir DIR]` or `fantastic send [--statedir DIR] <item>`";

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

/// The flags after `ai BACKEND`, up to the next recipe word.
#[derive(Default)]
struct AiFlags {
    port: Option<u16>,
    host: Option<String>,
    overflow: Option<String>,
    model: Option<String>,
    endpoint: Option<String>,
}

fn backend(word: &str, f: AiFlags) -> Result<Backend, String> {
    let host = f.host.clone().unwrap_or_else(|| "127.0.0.1".into());
    let only = |allowed: &[&str]| -> Result<(), String> {
        let given = [
            ("-p", f.port.is_some()),
            ("--host", f.host.is_some()),
            ("--kv-overflow", f.overflow.is_some()),
            ("--model", f.model.is_some()),
            ("--endpoint", f.endpoint.is_some()),
        ];
        match given.iter().find(|(n, set)| *set && !allowed.contains(n)) {
            Some((n, _)) => Err(format!("`ai {word}` does not take {n}")),
            None => Ok(()),
        }
    };
    match word {
        "vllm" => {
            only(&["-p", "--host", "--kv-overflow"])?;
            let port = f.port.ok_or("`ai vllm` needs -p <the server's port>")?;
            Ok(Backend::Vllm {
                host,
                port,
                kv_overflow: f.overflow.unwrap_or_else(|| "evict".into()),
            })
        }
        "ollama" => {
            only(&["-p", "--host"])?;
            let port = f.port.ok_or("`ai ollama` needs -p <the server's port>")?;
            Ok(Backend::Ollama { host, port })
        }
        "responses" => {
            only(&["--model", "--endpoint"])?;
            let model = f
                .model
                .ok_or("`ai responses` needs --model <the model name>")?;
            Ok(Backend::Responses {
                endpoint: f
                    .endpoint
                    .unwrap_or_else(|| fantastic_setup::root_ai::RESPONSES_ENDPOINT.into()),
                model,
            })
        }
        "openai" => {
            only(&["--model", "--endpoint"])?;
            let model = f
                .model
                .ok_or("`ai openai` needs --model <the model name>")?;
            let endpoint = f
                .endpoint
                .ok_or("`ai openai` needs --endpoint <the server's /v1 URL>")?;
            Ok(Backend::OpenAi { endpoint, model })
        }
        "anthropic" => {
            only(&["--model", "--endpoint"])?;
            let model = f
                .model
                .ok_or("`ai anthropic` needs --model <the model name>")?;
            Ok(Backend::Anthropic {
                endpoint: f
                    .endpoint
                    .unwrap_or_else(|| fantastic_setup::root_ai::ANTHROPIC_ENDPOINT.into()),
                model,
            })
        }
        other => Err(format!(
            "`ai` takes vllm, ollama, openai, responses or anthropic, got `{other}`"
        )),
    }
}

pub fn parse(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        recipes: Vec::new(),
        port: None,
        bind: None,
        headless: false,
        ai: None,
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
            "ai" => {
                push(&mut o.recipes, Recipe::Ai);
                let word = match args.get(i + 1).map(String::as_str) {
                    Some(w @ ("vllm" | "ollama" | "openai" | "responses" | "anthropic")) => {
                        w.to_string()
                    }
                    Some(w) if !w.starts_with('-') && !matches!(w, "canvas" | "run" | "ai") => {
                        return Err(format!(
                            "`ai` takes vllm, ollama, openai, responses or anthropic, got `{w}`"
                        ))
                    }
                    _ => {
                        i += 1;
                        continue;
                    }
                };
                i += 1;
                let mut f = AiFlags::default();
                while let Some(flag) = args.get(i + 1).map(String::as_str) {
                    match flag {
                        "-p" => {
                            i += 1;
                            f.port =
                                Some(port_of(&next(&mut i, "-p needs the server's port")?, "-p")?);
                        }
                        "--host" => {
                            i += 1;
                            f.host = Some(next(&mut i, "--host needs the server's host")?);
                        }
                        "--kv-overflow" => {
                            i += 1;
                            match next(&mut i, "--kv-overflow is evict or reject")?.as_str() {
                                k @ ("evict" | "reject") => f.overflow = Some(k.to_string()),
                                other => {
                                    return Err(format!(
                                        "--kv-overflow is evict or reject, got `{other}`"
                                    ))
                                }
                            }
                        }
                        "--model" => {
                            i += 1;
                            f.model = Some(next(&mut i, "--model needs the model name")?);
                        }
                        "--endpoint" => {
                            i += 1;
                            f.endpoint = Some(next(&mut i, "--endpoint needs a URL")?);
                        }
                        _ => break,
                    }
                }
                o.ai = Some(backend(&word, f)?);
            }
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
        let o = p("canvas ai").unwrap();
        assert_eq!(o.recipes, vec![Recipe::Canvas, Recipe::Ai]);
        assert_eq!(o.shows(), Some(Recipe::Ai));
        assert!(
            o.canvas() && o.headless && o.ai.is_none(),
            "the canvas runs headless"
        );
        assert_eq!(p("ai canvas").unwrap().shows(), Some(Recipe::Canvas));
        assert_eq!(
            p("canvas ai canvas").unwrap().recipes,
            vec![Recipe::Ai, Recipe::Canvas],
            "named twice runs once, last"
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
        assert!(p("ai --host 0.0.0.0").is_err());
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
        let n = p("ai").unwrap();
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
        assert!(
            p("ai --host 0.0.0.0").is_err(),
            "--host belongs to the canvas"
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
    fn ai_backends_with_or_without_canvas() {
        let v = p("ai vllm -p 10000").unwrap();
        assert!(!v.canvas());
        assert_eq!(
            v.ai,
            Some(Backend::Vllm {
                host: "127.0.0.1".into(),
                port: 10000,
                kv_overflow: "evict".into()
            })
        );
        assert_eq!(
            p("canvas ai vllm -p 1 --host h --kv-overflow reject")
                .unwrap()
                .ai,
            Some(Backend::Vllm {
                host: "h".into(),
                port: 1,
                kv_overflow: "reject".into()
            })
        );
        assert_eq!(
            p("ai ollama -p 11434").unwrap().ai,
            Some(Backend::Ollama {
                host: "127.0.0.1".into(),
                port: 11434
            })
        );
        assert_eq!(
            p("ai openai --model m --endpoint http://h:8090/v1")
                .unwrap()
                .ai,
            Some(Backend::OpenAi {
                endpoint: "http://h:8090/v1".into(),
                model: "m".into()
            })
        );
        assert!(p("ai openai --model m").unwrap_err().contains("--endpoint"));
        assert_eq!(
            p("ai responses --model m").unwrap().ai,
            Some(Backend::Responses {
                endpoint: fantastic_setup::root_ai::RESPONSES_ENDPOINT.into(),
                model: "m".into()
            })
        );
        assert_eq!(
            p("ai responses --model m --endpoint https://x/v1/responses")
                .unwrap()
                .ai,
            Some(Backend::Responses {
                endpoint: "https://x/v1/responses".into(),
                model: "m".into()
            })
        );
        assert!(p("ai vllm").is_err(), "no port is refused, never guessed");
        assert!(p("ai responses").is_err(), "no model is refused");
        assert_eq!(
            p("ai anthropic --model m").unwrap().ai,
            Some(Backend::Anthropic {
                endpoint: fantastic_setup::root_ai::ANTHROPIC_ENDPOINT.into(),
                model: "m".into()
            })
        );
        assert!(p("ai anthropic").is_err(), "no model is refused");
        assert!(p("ai openai").is_err());
        assert!(
            p("ai vllm -p 1 --model m").is_err(),
            "a flag the backend does not take is refused"
        );
        assert!(p("ai vllm -p 1 --kv-overflow drop").is_err());
        assert_eq!(
            p("ai vllm -p 1 canvas").unwrap().recipes,
            vec![Recipe::Ai, Recipe::Canvas],
            "flags end at the next recipe"
        );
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
}
