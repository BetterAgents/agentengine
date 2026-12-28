use std::path::Path;
use std::process::Command;

/// Gigabytes on the disk of a folder, where `df` can tell.
pub fn free(folder: &Path) -> Option<f64> {
    let table = Command::new("df").arg("-Pk").arg(folder).output().ok()?;
    let text = String::from_utf8_lossy(&table.stdout).into_owned();
    Some(text.lines().nth(1)?.split_whitespace().nth(3)?.parse::<f64>().ok()? / 1_048_576.0)
}
