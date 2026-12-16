use anyhow::{Context, Result};
use std::path::Path;
use waylens_core::AppConfig;

/// Load `config.toml` from disk, or write and return defaults if it does not exist yet.
pub fn load_or_init_config(path: &Path) -> Result<AppConfig> {
    if !path.exists() {
        let cfg = AppConfig::default();
        save_config(path, &cfg)?;
        return Ok(cfg);
    }

    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read config at {}", path.display()))?;
    let cfg: AppConfig = toml::from_str(&raw)
        .with_context(|| format!("failed to parse TOML config at {}", path.display()))?;
    Ok(cfg)
}

/// Atomically serialize and save `AppConfig` as TOML.
pub fn save_config(path: &Path, cfg: &AppConfig) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let body = toml::to_string_pretty(cfg)?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn creates_and_reloads_default_config() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("waylens/config.toml");
        let cfg1 = load_or_init_config(&cfg_path).unwrap();
        assert!(cfg_path.exists());
        let cfg2 = load_or_init_config(&cfg_path).unwrap();
        assert_eq!(cfg1, cfg2);
    }
}
