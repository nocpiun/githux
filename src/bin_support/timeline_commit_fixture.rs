//! Timeline and GraphQL shapes confirmed on nocpiun/gitlab-ui-react#149.

use serde_json::{Value, json};

pub const NODE: &str = "C_kwDOUGJX_toAKDcxMTg0ZjBkYjI1MDM2YTgwYWQwODBiZjQ1NjRiM2U3Mjg0ODZmZTI";
pub const SHA: &str = "71184f0db25036a80ad080bf4564b3e728486fe2";
pub const AVATAR_ID: u64 = 41898282;
pub const AVATAR_URL: &str = "https://avatars.githubusercontent.com/in/15368?v=4";
pub const UNSIGNED_NODE: &str = "fixture-unsigned-commit";
const UNSIGNED_SHA: &str = "1111111111111111111111111111111111111111";
/// Mixed Chinese/Latin subject: the timeline must shape the Han text with the bundled UI family
/// and the Latin text with the code family, without either of them falling back to an OS font.
pub const UNSIGNED_SUBJECT_HEAD: &str = "docs: 描述 timeline 的中英文混排提交标题";

pub fn unsigned_subject() -> String {
    format!(
        "{} {}",
        UNSIGNED_SUBJECT_HEAD,
        "with a long subject ".repeat(20)
    )
}

pub fn signed() -> Value {
    json!({
        "event": "committed", "node_id": NODE, "sha": SHA,
        "author": {"name": "GitHub Actions", "email": "actions@example.test", "date": "2026-11-20T10:00:00Z"},
        "committer": {"date": "2026-11-21T11:30:00Z"},
        "message": "chore: version packages\n\nThis body should stay out of the timeline row.",
        "verification": {"verified": true, "reason": "valid"}
    })
}

pub fn unsigned() -> Value {
    json!({
        "event": "committed", "node_id": UNSIGNED_NODE, "sha": UNSIGNED_SHA,
        "author": {"name": "Fixture Contributor"},
        "message": unsigned_subject(),
        "verification": {"verified": false, "reason": "unsigned"}
    })
}

pub fn unknown() -> Value {
    json!({"event": "committed", "sha": "fixture-unknown", "message": "Update notes"})
}

pub fn authors(ids: &Value) -> Value {
    let nodes: Vec<_> = ids.as_array().unwrap().iter().map(|id| match id.as_str() {
        Some(NODE) => json!({
            "id": NODE, "oid": SHA,
            "author": {"user": {"databaseId": AVATAR_ID, "login": "github-actions[bot]", "avatarUrl": AVATAR_URL}}
        }),
        Some(UNSIGNED_NODE) => json!({
            "id": UNSIGNED_NODE, "oid": UNSIGNED_SHA, "author": {"user": null}
        }),
        _ => Value::Null,
    }).collect();
    json!({"nodes": nodes})
}
