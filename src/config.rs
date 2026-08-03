use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub username: String,
    pub login_program: String,
    pub font_path: String,
    pub font_size: f32,
    pub terminal_rows: u16,
    pub scrollback_rows: usize,
    pub controls_width: usize,
    pub brightness: i32,
    pub idle_dim_seconds: u64,
    pub idle_off_seconds: u64,
    pub rescan_seconds: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            username: String::new(),
            login_program: "/bin/login".to_string(),
            font_path: "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf".to_string(),
            font_size: 19.0,
            terminal_rows: 24,
            scrollback_rows: 5000,
            controls_width: 430,
            brightness: 2,
            idle_dim_seconds: 120,
            idle_off_seconds: 600,
            rescan_seconds: 3,
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read config {}", path.display()))?;
        let cfg: Self = toml::from_str(&raw)
            .with_context(|| format!("invalid TOML in {}", path.display()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<()> {
        anyhow::ensure!(!self.username.trim().is_empty(), "config username cannot be empty");
        anyhow::ensure!(Path::new(&self.login_program).is_absolute(), "login_program must be an absolute path");
        anyhow::ensure!((10.0..=32.0).contains(&self.font_size), "font_size must be between 10 and 32");
        anyhow::ensure!((4..=200).contains(&self.terminal_rows), "terminal_rows must be between 4 and 200");
        anyhow::ensure!(self.scrollback_rows >= 100, "scrollback_rows must be at least 100");
        anyhow::ensure!(self.idle_off_seconds == 0 || self.idle_off_seconds >= self.idle_dim_seconds,
            "idle_off_seconds must be zero or >= idle_dim_seconds");
        Ok(())
    }
}
