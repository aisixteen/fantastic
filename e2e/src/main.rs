//! `fantastic-e2e` — THE LAUNCHER, and every Rust probe compiled in.
//!
//!     cargo run --manifest-path e2e/Cargo.toml --locked -- --only-free --group kernel --lanes 999
//!
//! `fantastic-e2e probe <test dir>` runs ONE probe in this process (what the
//! launcher spawns per test, in its own process group, its output the test's log).
//! `fantastic-e2e meter --port P --upstream URL --out meter.jsonl` is the usage meter
//! (`E2E_METER=1`).
//! `fantastic-e2e meter-report <run dir>…` prints the per-test tokens and dollars of a metered run.
//! `fantastic-e2e build --out <dir> [--profile p] [--target t]` writes the prebuilt artifacts a run takes from `E2E_ARTIFACTS=<dir>`.
//! `fantastic-e2e gym …` is the Exercism benchmark (`gym --help` for the flags).
//! `fantastic-e2e app-e2e --app <fantastic-app>` and `app-smoke --root <dir> -- <cmd>` are the desktop app's CI drivers.
//! `fantastic-e2e container-check`, `boot-check`, `e2e-system` drive a built image (container, QEMU) from outside;
//! `gen-head` prints the container's head page (see `ci/mod.rs`).

mod registry {
    include!(concat!(env!("OUT_DIR"), "/probes.rs"));
}

use std::path::PathBuf;

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.first().map(String::as_str) == Some("meter") {
        std::process::exit(fantastic_e2e::meter::serve_main(&argv[1..]));
    }
    if argv.first().map(String::as_str) == Some("meter-report") {
        std::process::exit(fantastic_e2e::agentic::pricing::report_main(&argv[1..]));
    }
    match argv.first().map(String::as_str) {
        Some("build") => std::process::exit(fantastic_e2e::build_out::main(&argv[1..])),
        Some("gym") => std::process::exit(fantastic_e2e::gym::main(&argv[1..])),
        Some("app-e2e") => std::process::exit(fantastic_e2e::app::e2e::main(&argv[1..])),
        Some("app-smoke") => std::process::exit(fantastic_e2e::app::smoke::main(&argv[1..])),
        Some("container-check") => std::process::exit(fantastic_e2e::ci::container::main(&argv[1..])),
        Some("flatpak-sources") => std::process::exit(fantastic_e2e::ci::flatpak::main(&argv[1..])),
        Some("gen-head") => std::process::exit(fantastic_e2e::ci::head::main(&argv[1..])),
        #[cfg(unix)]
        Some("boot-check") => std::process::exit(fantastic_e2e::ci::boot::main(&argv[1..])),
        #[cfg(unix)]
        Some("e2e-system") => std::process::exit(fantastic_e2e::ci::system::main(&argv[1..])),
        _ => {}
    }
    if argv.first().map(String::as_str) == Some("probe") {
        let Some(rel) = argv.get(1) else {
            println!("{}", fantastic_e2e::runner::USAGE);
            std::process::exit(2);
        };
        let rel = rel.trim_end_matches('/');
        let Some((_, probe)) = registry::PROBES.iter().find(|(r, _)| *r == rel) else {
            let known: Vec<&str> = registry::PROBES.iter().map(|(r, _)| *r).collect();
            println!("no probe compiled in for {rel:?}; known: {known:?}");
            std::process::exit(2);
        };
        let dir: PathBuf = fantastic_e2e::repo_root().join(rel);
        std::process::exit(fantastic_e2e::probe::main(probe, dir));
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("a tokio runtime");
    let code = rt.block_on(fantastic_e2e::runner::main(&argv, registry::PROBES));
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::registry::PROBES;

    /// The tree as checked in: every `runner: probe.rs` test has its probe, each
    /// probe plays its own `test.yaml` id.
    #[test]
    fn the_checked_in_registry_matches_the_suite() {
        let all = fantastic_e2e::suite::load(&fantastic_e2e::repo_root()).unwrap();
        assert!(!all.is_empty(), "no ported tests found");
        assert_eq!(fantastic_e2e::runner::check_registry(&all, PROBES), Vec::<String>::new());
        assert!(fantastic_e2e::suite::check_muted(&all).is_empty());
        assert!(fantastic_e2e::runner::check_rosters(&all, PROBES).is_empty());
    }
}
