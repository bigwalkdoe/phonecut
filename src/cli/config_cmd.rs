use std::path::PathBuf;

use crate::config::Config;

pub fn show(config: &Config, source: Option<&PathBuf>) {
    println!(
        "{}",
        serde_json::to_string_pretty(config).expect("config serializes to JSON")
    );
    match source {
        Some(path) => eprintln!("# source: {}", path.display()),
        None => eprintln!("# source: defaults"),
    }
}

pub fn validate(config: &Config) -> anyhow::Result<()> {
    config.validate()?;
    println!("ok");
    Ok(())
}
