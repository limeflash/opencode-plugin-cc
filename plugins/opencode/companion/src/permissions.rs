//! Permission profiles for opencode.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::hash::{BuildHasher, Hasher};
pub const CONFIG_CONTENT_ENV: &str = "OPENCODE_CONFIG_CONTENT";
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Profile {
    ReadOnly,
    Write,
}
pub fn readonly_agent_name() -> String {
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
    );
    h.write_u32(std::process::id());
    format!("occ-ro-{:08x}", h.finish() as u32)
}
fn merge(base: &mut Value, overlay: Value) {
    if let (Value::Object(a), Value::Object(b)) = (&mut *base, &overlay) {
        for (k, v) in b {
            merge(a.entry(k.clone()).or_insert(Value::Null), v.clone());
        }
    } else {
        *base = overlay;
    }
}
pub fn config_content(
    profile: Profile,
    existing: Option<&str>,
    agent_name: Option<&str>,
) -> String {
    let mut base = existing
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let overlay = match profile {
        Profile::ReadOnly => {
            let name = agent_name.expect("read-only agent name required");
            json!({"agent":{name:{"mode":"primary","description":"opencode-companion read-only","permission":{"*":"deny","read":"allow","grep":"allow","glob":"allow","list":"allow","external_directory":"deny"}}},"permission":{"bash":"deny","edit":"deny","webfetch":"deny","websearch":"deny","task":"deny","external_directory":"deny"}})
        }
        Profile::Write => {
            json!({"permission":{"external_directory":"deny","edit":"allow","bash":"allow","webfetch":"allow"}})
        }
    };
    merge(&mut base, overlay);
    base.to_string()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlay() {
        let v: Value = serde_json::from_str(&config_content(
            Profile::ReadOnly,
            Some(r#"{"permission":{"bash":"allow"},"x":1}"#),
            Some("ro"),
        ))
        .expect("json");
        assert_eq!(v["permission"]["bash"], "deny");
        assert_eq!(v["x"], 1);
        assert_eq!(v["agent"]["ro"]["permission"]["read"], "allow");
    }
}
