//! Right workspace sidebar: two-level open-tab tree, reversible open/close animation, mirrored
//! left-edge round resize sash, narrow overlay layout, and smooth active-row background.

pub(crate) mod active;
pub(crate) mod render;
pub(crate) mod state;

pub(crate) use active::RightSidebarActive;
pub(crate) use render::RowFocusKey;
pub(crate) use state::{RightSidebarDrag, RightSidebarState};

#[cfg(test)]
mod tests;
