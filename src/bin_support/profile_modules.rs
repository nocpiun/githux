// Thin standalone assembly for the reusable Profile Overview and its existing
// ReaderView/scrollbar dependencies. No product Shell, app or routes are
// included; `examples/profile.rs` uses this real tree.
#![allow(dead_code, unused_imports)]

#[path = "../ui/avatar.rs"]
pub mod avatar;
#[path = "../ui/badge.rs"]
pub mod badge;
#[path = "../ui/compact_status.rs"]
pub mod compact_status;
#[path = "../ui/content_tabs.rs"]
pub mod content_tabs;
#[path = "../ui/geometry.rs"]
pub mod geometry;
#[path = "../ui/profile/mod.rs"]
pub mod profile;
#[path = "../ui/reader/mod.rs"]
pub mod reader;
#[path = "../ui/relative_time.rs"]
pub mod relative_time;
#[path = "../ui/script_runs.rs"]
pub(crate) mod script_runs;
#[path = "../ui/scroll/mod.rs"]
pub mod scroll;
#[path = "../ui/tab_underline.rs"]
pub mod tab_underline;
#[path = "../ui/tooltip.rs"]
pub mod tooltip;
