//! The fields a `web` agent's record carries, beside the ones every record has
//! (issue #642).

use schemars::JsonSchema;

/// The fields a web host's record carries.
#[derive(Debug, JsonSchema)]
pub struct Record {
    /// The TCP port to listen on; required to boot (no default). `0` asks the OS for a free one, and `reflect` reports the port it got.
    pub port: Option<u16>,
    /// The name the Host/Origin guard knows this host by; loopback when absent.
    #[schemars(length(min = 1))]
    pub host: Option<String>,
    /// The address the listener binds when it differs from `host` (`0.0.0.0` publishes the host).
    #[schemars(length(min = 1))]
    pub bind: Option<String>,
    /// Further browser origins (exact strings) a page may call this host from.
    pub allowed_origins: Option<Vec<String>>,
    /// The hosts `request` may call, each `scheme://host[:port]` (a leading `*.` on the host admits its subdomains); absent or empty = no outbound call.
    pub request_allow: Option<Vec<String>>,
    /// The credential store `request` reads a host's key from (an agent id); absent = no key is read.
    #[schemars(length(min = 1))]
    pub credential_store_id: Option<String>,
    /// The client sink the boot tells where it listens (an agent id); `cli` when absent.
    #[schemars(length(min = 1))]
    pub sink: Option<String>,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
