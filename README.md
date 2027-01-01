# Aisixteen Fantastic

*A medium that unifies humans and AIs into a single workspace.*

[![License: AGPL-3.0-or-later](https://img.shields.io/badge/license-AGPL--3.0--or--later-blue.svg)](LICENSE)
![status: alpha](https://img.shields.io/badge/status-alpha-orange)
[![release](https://img.shields.io/github/v/release/aisixteen/fantastic)](https://github.com/aisixteen/fantastic/releases/latest)
[![crates.io](https://img.shields.io/crates/v/fantastic)](https://crates.io/crates/fantastic)

[![Aisixteen Fantastic: watch the 2-minute video](media/hero-poster.jpg)](media/hero.mp4)

Fantastic runs in a folder on your computer. AI chats, terminals, files, programs and
schedules are all **agents** in one tree, and every one of them is reached with the same
call, `send`. You work with them in the terminal or on a canvas in the browser; an AI
works with them by sending the same calls you do.

It is one program, written in Rust. It brings no model: you connect your own (vLLM,
Ollama, the OpenAI Responses API, Anthropic, or a server that speaks the OpenAI form).

**Status: alpha.** This page describes the `main` branch. The last release, v0.0.6, is
older: it has no setup inside the chat (it starts an AI with `fantastic ai BACKEND`), and
the canvas looks different.

## Install

macOS on Apple silicon, Linux on x86_64 and arm64, Windows on x86_64. Take the archive for
your computer from the
[latest release](https://github.com/aisixteen/fantastic/releases/latest):

| computer | archive |
|---|---|
| Mac, Apple silicon | `fantastic-aarch64-apple-darwin.tar.gz` |
| Linux x86_64 | `fantastic-x86_64-unknown-linux-musl.tar.gz` |
| Linux arm64 | `fantastic-aarch64-unknown-linux-musl.tar.gz` |
| Windows x86_64 | `fantastic-x86_64-pc-windows-msvc.zip` |

```sh
A=fantastic-aarch64-apple-darwin.tar.gz          # the row for this computer
U=https://github.com/aisixteen/fantastic/releases/latest/download
curl -fsSLO "$U/$A" && curl -fsSLO "$U/SHA256SUMS"
grep " $A\$" SHA256SUMS | shasum -a 256 -c -     # Linux: sha256sum -c -
tar xzf "$A" fantastic && sudo mv fantastic /usr/local/bin/
```

On Windows, unpack the zip and put `fantastic.exe` on your `PATH`.

What this page describes, from source (Rust 1.88 or newer and a C compiler):

```sh
cargo install --locked --git https://github.com/aisixteen/fantastic fantastic-tui
```

There is also a desktop app: [`docs/desktop-app.md`](docs/desktop-app.md).

## First run

```sh
cd my-project
fantastic            # in the terminal
fantastic canvas     # or in the browser: open the address in the line `the canvas: http://…`
```

The first start makes a folder `.fantastic/` in `my-project`, with a canvas and one chat,
`lead`. The chat begins by asking which AI it is to use: provider, address, key, model,
settings. You answer with a button or a number, and nothing is made before you choose
`Apply`. A key is never typed into the chat; it shows a command that reads the key hidden.
Later, `/setup` or the button `setup` under the chat changes any of it.

To stop: `Ctrl-C` twice in the terminal UI, `Ctrl-C` for `fantastic canvas`. The next start
in the same folder goes on from there.

To remove it: delete `.fantastic/` in the project, `~/.fantastic`, and the program. A key
you put in the system's keychain stays there until you delete it.

## With your coding agent

`fantastic mcp` is an MCP server over stdio with two tools, `reflect` and `send`. For
Claude Code, for example:

```sh
claude mcp add fantastic -- fantastic mcp
```

It joins the kernel that runs in the folder, or starts one. The client begins with `reflect` on
the target `canvas_root`, which shows the canvas and what is on it. In a new installation it may
look, put file agents and MCP connections on the canvas, and store a key. It cannot write to a
chat or run a command until you give it a line for that. An agent that runs `fantastic` without
a terminal gets a text that says what it is and how to call it; nothing is started
and nothing is written.

## Commands

| command | what it does |
|---|---|
| `fantastic` | the terminal UI |
| `fantastic canvas [--port N] [--host ADDR]` | the canvas in the browser |
| `fantastic --headless [--port N] [--host ADDR]` | no screen: the kernel's messages on stdout |
| `fantastic [canvas] run CMD [ARGS]` | a program of yours in a terminal |
| `fantastic mcp` | the MCP server for a coding agent |
| `fantastic send '<item json>'` | one call into the running kernel; prints that it was accepted, not the reply |

One kernel runs per folder. While it runs, `fantastic` and `fantastic mcp` started there join
it; `fantastic canvas` is refused. `--statedir DIR` and `--workdir DIR` name other folders.

## Files and keys

| where | what |
|---|---|
| `<project>/.fantastic/` | this project's agents, chats and settings; its `readme.md` names each file |
| `~/.fantastic/user/credentials/` | keys kept in a file (readable by you only) |
| the system's keychain | keys, if you choose it in the setup |
| `~/.fantastic/fantastics/` | the projects you chose to list there; none by default |

`FANTASTIC_HOME` names another place for `~/.fantastic`. A key is bound to one host: it is
sent there and nowhere else. Fantastic sends no telemetry.

## What an agent may do

An agent reaches the agents under it and nothing else, unless its record has a line that
allows it. The lines are in plain YAML, and `reflect` shows them.

A new installation is **open to you and your first chat**, inside your own account:

- the canvas and the chat `lead` can start terminals and run any command, as you;
- there is no sandbox around a command that was started;
- the file agent keeps to the project's folder, a command does not;
- the canvas listens on `127.0.0.1` and asks for no password: whoever can reach the port can
  use it. `--host 0.0.0.0` opens it to your network. Do that only where you trust everybody.

To narrow it, change the lines or an agent's `allowed` commands. Report a security problem
privately: [`SECURITY.md`](SECURITY.md).

## How it works

Everything goes through one call: a list of items, each with a target and a payload.

```json
{"target": "canvas_root", "payload": {"type": "reflect", "tier": "detailed"}}
```

The reply says what the agent is, which agents are under it, and which calls you may make on it
and how. `reflect` works on every agent you may reach. That is all an AI is given, too: there is
no client library, the protocol is the API.

- **Calls never block.** A call is accepted at once and its reply arrives later as a message.
  `ps` lists what runs, `cancel` ends it.
- **Chats keep everything.** Long history is folded, not deleted; the AI can search and
  recall it.
- **New kinds of agents** are a YAML file, or a program of yours in any language.
- **Kernels connect** to each other directly or through a relay.

More: [the canvas, agents and keys](docs/canvas.md) ·
[compared with other harnesses](docs/harnesses.md) ·
[articles](https://aisixteen.com/fantastic/foundations/)

## Runtime

The Rust host ([`src/lib/rust/`](src/lib/rust/)) is the one kernel. The canvas page
([`src/tui/web/canvas/`](src/tui/web/canvas/)) is a thin client of it over one socket. The
[`contract/`](contract/) corpus holds the protocol as data.

## Working on it

Build, test and lint: [`CONTRIBUTING.md`](CONTRIBUTING.md). What each test covers:
[`docs/coverage.md`](docs/coverage.md). Changes: [`CHANGELOG.md`](CHANGELOG.md). Plans:
[the board](https://github.com/orgs/aisixteen/projects/1) and
[#57](https://github.com/aisixteen/fantastic/issues/57). Why it exists:
[`THESIS.md`](THESIS.md).

## License & brand

AGPL-3.0-or-later ([`LICENSE`](LICENSE)). To cite it: [`CITATION.cff`](CITATION.cff).

**Trademarks (AGPL §7):** **AISIXTEEN®** (U.S. Reg. No. 7,238,635; Int'l Reg. No.
1720602) is a registered trademark of Koreniuk Oleksandr Vasylovych; "Aisixteen
Fantastic" is a trademark of the same owner. The license grants no rights in these
marks, so a fork must ship under a different name.
