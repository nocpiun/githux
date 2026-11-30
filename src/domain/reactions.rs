use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Counts reported by GitHub. Missing keys have no known count.
pub type Reactions = BTreeMap<Reaction, u64>;

/// Declaration order matches GitHub's reaction picker and controls display order.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Reaction {
    #[serde(alias = "+1")]
    ThumbsUp,
    #[serde(alias = "-1")]
    ThumbsDown,
    #[serde(alias = "laugh")]
    Laugh,
    #[serde(alias = "hooray")]
    Hooray,
    #[serde(alias = "confused")]
    Confused,
    #[serde(alias = "heart")]
    Heart,
    #[serde(alias = "rocket")]
    Rocket,
    #[serde(alias = "eyes")]
    Eyes,
}
