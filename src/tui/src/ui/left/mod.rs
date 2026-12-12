//! THE LEFT PANE (#871): three agents, each drawn by a renderer compiled into the TUI and
//! picked by its bundle name (its `handler_module`, [`Renderer::of`]):
//!
//!   - the sidebar (`sidebar.tools`, `left/sidebar.rs`): its parts side by side;
//!   - the kernel list (`kernels.tools`, `left/kernels.rs`): one tile per kernel;
//!   - the agent list (`agents.tools`, `left/agents/`): the tree, flat and rail looks.
//!
//! The frame, the keys and the mouse reach the left pane only through these renderers.

pub mod agents;
pub mod kernels;
pub mod sidebar;

/// A renderer of the left pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renderer {
    Sidebar,
    Kernels,
    Agents,
}

impl Renderer {
    /// The renderer an agent's bundle name picks; none for any other bundle.
    #[must_use]
    pub fn of(handler_module: Option<&str>) -> Option<Self> {
        match handler_module? {
            fantastic_sidebar::HANDLER_MODULE => Some(Self::Sidebar),
            fantastic_kernels::HANDLER_MODULE => Some(Self::Kernels),
            fantastic_agents::HANDLER_MODULE => Some(Self::Agents),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_of_the_three_bundles_picks_its_renderer_and_no_other_bundle_picks_one() {
        assert_eq!(Renderer::of(Some("sidebar.tools")), Some(Renderer::Sidebar));
        assert_eq!(Renderer::of(Some("kernels.tools")), Some(Renderer::Kernels));
        assert_eq!(Renderer::of(Some("agents.tools")), Some(Renderer::Agents));
        assert_eq!(Renderer::of(Some("user.tools")), None);
        assert_eq!(Renderer::of(None), None, "a bare grouping node");
    }
}
