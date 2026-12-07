//! fantastic OS, the kiosk, as a library: the fantastic base ([`fantastic_tui`]) plus the
//! machine's agents, built from the base's public crates only.
//!
//! - [`register`] is the base's `Extra`: it adds the six system agents' bundles
//!   (`power.tools`, `network.tools`, `audio.tools`, `displays.tools`,
//!   `notifications.tools`, `lock.tools`) to the registry, after the stock set.
//! - [`BLUEPRINT`] seeds the six agents under `user` on a fresh folder. `user` calls them by
//!   position (they are its children), so their records carry no lines. An agent's view
//!   is its bundle's renderer ([`fantastic_system_agents::renderer`]): nothing in the record.
//!
//! The OS connections are the bundles': made once per process on first use, and an
//! agent whose service is missing says so (`available: false`), it does not fail
//! the boot.

pub use fantastic_system_agents::{HANDLER_MODULES, IDS};

/// The kiosk's blueprint: the six agents under `user`, for `fantastic_tui::seed_dir_with`.
pub const BLUEPRINT: &str = include_str!("blueprint.yaml");

/// The base's `Extra` for the kiosk binary: the system agents' bundles, on the
/// machine's real OS ports (Linux only; elsewhere they answer `available: false`).
pub fn register(reg: &mut fantastic_kernel::BundleRegistry) {
    fantastic_system_agents::register(reg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_run_seeds_all_six_agents_under_user_with_their_plain_ids() {
        let dir = std::env::temp_dir().join(format!("kiosk-seed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(
            fantastic_tui::seed_dir_with(&dir, &[BLUEPRINT]).unwrap(),
            "a fresh folder is seeded"
        );
        let found: Vec<String> = walk(&dir);
        for id in IDS {
            assert!(
                found
                    .iter()
                    .any(|p| p.ends_with(&format!("/user/agents/{id}/agent.yaml"))),
                "{id} is a child of user, id as written: {found:?}"
            );
        }
        assert!(
            !fantastic_tui::seed_dir_with(&dir, &[BLUEPRINT]).unwrap(),
            "a second run writes nothing"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn walk(dir: &std::path::Path) -> Vec<String> {
        let mut out = vec![];
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p.to_string_lossy().replace('\\', "/"));
            }
        }
        out
    }

    /// Each renderer draws state and sends intents to its own agent only (`ctx.agent`).
    #[test]
    fn each_renderer_calls_only_its_own_agent() {
        for id in IDS {
            let js = fantastic_system_agents::renderer(id).unwrap();
            assert!(js.contains("export function mount(ctx)"), "{id} is an ES module renderer");
            assert!(js.contains("ctx.agent.on("), "{id} hears its state");
            assert!(js.contains("ctx.agent.call("), "{id} calls its own agent");
            assert!(!js.contains("fantastic."), "{id} names no other target");
        }
    }

    #[test]
    fn register_adds_the_six_bundles_to_a_registry() {
        let mut reg = fantastic_kernel::BundleRegistry::new();
        for module in HANDLER_MODULES {
            assert!(reg.get(module).is_none(), "{module}: not there before");
        }
        register(&mut reg);
        for module in HANDLER_MODULES {
            assert!(
                reg.get(module).is_some(),
                "{module}: registered by the kiosk"
            );
        }
    }
}
