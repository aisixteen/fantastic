//! THE FANTASTIC OS SYSTEM AGENTS (Phase 10, #55) as bundles. Each agent is a
//! pure ViewModel (`fantastic-system`) run by the generic [`driver`] against an
//! OS port (`sys`); only `sys/linux` talks to the machine. The six agents:
//! `power`, `network`, `audio`, `displays`, `notifications` and `lock`.

pub mod audio;
pub mod displays;
pub mod driver;
pub mod lock;
pub mod network;
pub mod notifications;
pub mod power;
pub mod sys;

/// This crate's refusal and error texts.
static TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));

/// This crate's text `key` with its parameters filled.
fn text(key: &str, params: &[(&str, &str)]) -> String {
    TEXTS.render(key, params)
}

/// The `handler_module` of each agent: the blueprint seeds one agent of each, and host code
/// knows an agent by its bundle, never by its id (#920).
pub const HANDLER_MODULES: [&str; 6] = [
    power::HANDLER_MODULE,
    network::HANDLER_MODULE,
    audio::HANDLER_MODULE,
    displays::HANDLER_MODULE,
    notifications::HANDLER_MODULE,
    lock::HANDLER_MODULE,
];

/// What the renderer of an agent of bundle `handler_module` may call (its own verbs).
pub fn verbs(handler_module: &str) -> &'static [&'static str] {
    match handler_module {
        power::HANDLER_MODULE => &power::VERBS,
        network::HANDLER_MODULE => &network::VERBS,
        audio::HANDLER_MODULE => &audio::VERBS,
        displays::HANDLER_MODULE => &displays::VERBS,
        notifications::HANDLER_MODULE => &notifications::VERBS,
        lock::HANDLER_MODULE => &lock::VERBS,
        _ => &[],
    }
}

/// The renderer of an agent of bundle `handler_module`: the ES module the canvas page mounts
/// in its frame.
pub fn renderer(handler_module: &str) -> Option<&'static str> {
    match handler_module {
        power::HANDLER_MODULE => Some(power::RENDERER),
        network::HANDLER_MODULE => Some(network::RENDERER),
        audio::HANDLER_MODULE => Some(audio::RENDERER),
        displays::HANDLER_MODULE => Some(displays::RENDERER),
        notifications::HANDLER_MODULE => Some(notifications::RENDERER),
        lock::HANDLER_MODULE => Some(lock::RENDERER),
        _ => None,
    }
}

/// Register every system agent's bundle, on the machine's real OS port.
pub fn register(reg: &mut fantastic_kernel::BundleRegistry) {
    reg.register(power::HANDLER_MODULE, power::PowerBundle::new());
    reg.register(network::HANDLER_MODULE, network::NetworkBundle::new());
    reg.register(audio::HANDLER_MODULE, audio::AudioBundle::new());
    reg.register(displays::HANDLER_MODULE, displays::DisplaysBundle::new());
    reg.register(
        notifications::HANDLER_MODULE,
        notifications::NotificationsBundle::new(),
    );
    reg.register(lock::HANDLER_MODULE, lock::LockBundle::new());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The resource file loads, and every call names a key it holds with exactly its
    /// parameters.
    #[test]
    fn the_texts_match_their_calls() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let problems = fantastic_kernel::refusal::check::check_sources(&TEXTS, &root);
        assert!(problems.is_empty(), "{problems:#?}");
    }

    /// A PIN and a Wi-Fi password are recorded as `[secret]` only.
    #[test]
    fn the_secret_arguments_are_marked() {
        use fantastic_kernel::bundle::Handler;
        let marks = |b: &dyn Fn(&serde_json::Value) -> Vec<String>, p| b(&p);
        let lock = lock::LockBundle::new();
        let set = serde_json::json!({"type": "set_pin", "new": "1234", "old": "4321"});
        let got = marks(&|p| Handler::payload_secret(&lock, p), set);
        assert!(["pin", "new", "old"]
            .iter()
            .all(|k| got.contains(&k.to_string())));
        let network = network::NetworkBundle::new();
        let connect = serde_json::json!({"type": "connect", "ssid": "a", "password": "p"});
        assert_eq!(
            marks(&|p| Handler::payload_secret(&network, p), connect),
            ["password"]
        );
    }
}
