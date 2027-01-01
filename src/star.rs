//! Asks once, and only after viadns has proven useful, for a star on GitHub.

use std::fs;
use std::path::Path;

use anyhow::{anyhow, Result};
use reqwest::Url;

use crate::browser;
use crate::recovery::state_dir;

const REPOSITORY_URL: &str = "https://github.com/BatuhanKas/viadns";
const SUCCESSES_BEFORE_ASKING: u32 = 5;
const ASKED: &str = "asked";

pub fn open_page() -> Result<()> {
    browser::open(&Url::parse(REPOSITORY_URL)?)
}

/// Counts a start after which blocked sites opened. Prints `ask` a single time, independent of
/// updates. The count stays on this computer.
pub fn count_success() -> Result<()> {
    let dir = state_dir().ok_or_else(|| anyhow!("no home directory"))?;
    fs::create_dir_all(&dir)?;
    if is_due_after_success(&dir.join("star-prompt.txt"))? {
        println!("ask");
    }
    Ok(())
}

fn is_due_after_success(path: &Path) -> Result<bool> {
    let state = fs::read_to_string(path).unwrap_or_default();
    if state.trim() == ASKED {
        return Ok(false);
    }
    let count = state.trim().parse::<u32>().unwrap_or(0).saturating_add(1);
    let is_due = count >= SUCCESSES_BEFORE_ASKING;
    // Saved before the question is shown: if this fails, asking again and again would be worse
    // than never asking.
    fs::write(
        path,
        if is_due {
            ASKED.to_string()
        } else {
            count.to_string()
        },
    )?;
    Ok(is_due)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_exactly_once_after_enough_successes() {
        let path = std::env::temp_dir().join(format!("viadns-star-{}", std::process::id()));
        let _ = fs::remove_file(&path);
        let asked: Vec<bool> = (0..20)
            .map(|_| is_due_after_success(&path).unwrap())
            .collect();
        assert_eq!(asked.iter().filter(|&&due| due).count(), 1);
        assert!(asked[SUCCESSES_BEFORE_ASKING as usize - 1]);
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn stays_quiet_when_the_answer_cannot_be_saved() {
        let missing = std::env::temp_dir().join("viadns-no-such-dir/star");
        for _ in 0..10 {
            assert!(is_due_after_success(&missing).is_err());
        }
    }
}
