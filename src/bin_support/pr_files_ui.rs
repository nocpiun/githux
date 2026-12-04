// The standalone fixture does not use the repository/global pager entry points and status variants.
#[allow(dead_code)]
#[path = "../ui/compact_status.rs"]
mod compact_status;
#[allow(dead_code)]
#[path = "../ui/geometry.rs"]
pub mod geometry;
#[path = "../ui/pr_files/mod.rs"]
pub mod pr_files;
#[allow(dead_code)]
#[path = "../ui/script_runs.rs"]
pub(crate) mod script_runs;
#[allow(dead_code, unused_imports)]
#[path = "../ui/scroll/mod.rs"]
pub mod scroll;
#[path = "../ui/tooltip.rs"]
mod tooltip;
#[allow(dead_code)]
#[path = "../ui/work_list_pager.rs"]
mod work_list_pager;
