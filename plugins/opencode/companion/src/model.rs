//! Model selection: explicit → configured default → none (opencode's own default), with aliases and
//! resolution of short names against `opencode models` (cached 1 h in state).

use crate::state::{Config, Store};

#[derive(Debug, Clone, PartialEq)]
pub enum Resolution {
    /// Pass this `provider/model` to `-m`.
    Model(String),
    /// Let opencode use its configured default.
    Default,
}

/// Pure resolution against a known model list (no I/O). `requested` None → `config.default_model`.
/// Rules (DESIGN.md §3): contains `/` → as is; config alias; exact match on the part after `/`;
/// unique case-insensitive substring of the full id; several → Err listing up to 10 candidates and
/// suggesting `/opencode:setup --alias`; none → Err suggesting `/opencode:models`.
pub fn resolve_in(
    requested: Option<&str>,
    config: &Config,
    models: &[String],
) -> anyhow::Result<Resolution> {
    let Some(name) = requested.or(config.default_model.as_deref()) else {
        return Ok(Resolution::Default);
    };
    if name.contains('/') {
        return Ok(Resolution::Model(name.to_owned()));
    }
    if let Some(alias) = config.aliases.get(name) {
        return Ok(Resolution::Model(alias.clone()));
    }
    let mut matches: Vec<_> = models
        .iter()
        .filter(|m| m.split_once('/').is_some_and(|(_, n)| n == name))
        .collect();
    if matches.is_empty() {
        let needle = name.to_lowercase();
        matches = models
            .iter()
            .filter(|m| m.to_lowercase().contains(&needle))
            .collect();
    }
    match matches.len() {
        1 => Ok(Resolution::Model(matches[0].clone())),
        0 => anyhow::bail!("No model found for {name}. Run /opencode:models."),
        _ => anyhow::bail!(
            "Ambiguous model {name}: {}. Use /opencode:setup --alias.",
            matches
                .iter()
                .take(10)
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// [`resolve_in`] with the cached list, refreshing it (via [`list_models`]) when stale or on a miss.
pub fn resolve(requested: Option<&str>, store: &Store) -> anyhow::Result<Resolution> {
    let state = store.load();
    let direct = requested.or(state.config.default_model.as_deref());
    if direct.is_none()
        || direct.is_some_and(|n| n.contains('/') || state.config.aliases.contains_key(n))
    {
        return resolve_in(requested, &state.config, &[]);
    }
    if let Some(cache) = &state.config.models_cache {
        let fresh = time::OffsetDateTime::parse(
            &cache.fetched_at,
            &time::format_description::well_known::Rfc3339,
        )
        .ok()
        .is_some_and(|t| {
            let age = time::OffsetDateTime::now_utc() - t;
            age >= time::Duration::ZERO && age < time::Duration::hours(1)
        });
        if fresh {
            if let Ok(result) = resolve_in(requested, &state.config, &cache.models) {
                return Ok(result);
            }
        }
    }
    let models = list_models()?;
    store.update(|s| {
        s.config.models_cache = Some(crate::state::ModelsCache {
            fetched_at: crate::now_rfc3339(),
            models: models.clone(),
        })
    })?;
    resolve_in(requested, &state.config, &models)
}

/// Run `opencode models` and return non-empty trimmed lines that look like `provider/model`.
pub fn list_models() -> anyhow::Result<Vec<String>> {
    let mut cmd = std::process::Command::new(crate::opencode::opencode_bin());
    cmd.arg("models");
    // opencode 2 would otherwise start its background service and leave it running.
    if crate::opencode::cli_major() >= 2 {
        cmd.arg("--standalone");
    }
    let output = crate::process::output_within(&mut cmd, std::time::Duration::from_secs(60))
        .map_err(crate::opencode::spawn_error)?;
    anyhow::ensure!(
        output.status.success(),
        "opencode models failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|s| {
            s.split_once('/')
                .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
                && !s.chars().any(char::is_whitespace)
        })
        .map(str::to_owned)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolution_rules() {
        let mut config = Config::default();
        config.aliases.insert("fast".into(), "a/b".into());
        let models = vec!["a/one".into(), "b/two".into(), "c/one".into()];
        assert_eq!(
            resolve_in(None, &config, &models).expect("valid test or invariant"),
            Resolution::Default
        );
        assert_eq!(
            resolve_in(Some("fast"), &config, &models).expect("valid test or invariant"),
            Resolution::Model("a/b".into())
        );
        assert_eq!(
            resolve_in(Some("two"), &config, &models).expect("valid test or invariant"),
            Resolution::Model("b/two".into())
        );
        assert!(resolve_in(Some("one"), &config, &models).is_err());
        assert!(resolve_in(Some("missing"), &config, &models).is_err());
    }
}
