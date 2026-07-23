use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::{NamedPath, expand_path};

const LEGACY_METADATA: &str = "Metadata: Copied from NightWatch/Settings/AI/AGENTS.md";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstructionRow {
    pub name: String,
    pub path: PathBuf,
    pub status: String,
    pub detail: String,
}

pub fn rows(source_path: &Path, targets: &[NamedPath]) -> Result<Vec<InstructionRow>> {
    let source_path = expand_path(source_path)?;
    let source_text = if source_path.exists() {
        read_text(&source_path)?
    } else {
        String::new()
    };
    targets
        .iter()
        .map(|target| {
            let path = expand_path(&target.path)?;
            let (status, detail) = status(&source_text, &path)?;
            Ok(InstructionRow {
                name: target.name.clone(),
                path,
                status,
                detail,
            })
        })
        .collect()
}

pub fn sync(source_path: &Path, target_path: &Path) -> Result<()> {
    let source_text = read_text(&expand_path(source_path)?)?;
    let target_path = expand_path(target_path)?;
    if let Some(parent) = target_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create instruction directory {}", parent.display()))?;
    }
    fs::write(&target_path, render(&source_text))
        .with_context(|| format!("write instruction file {}", target_path.display()))
}

fn status(source_text: &str, target_path: &Path) -> Result<(String, String)> {
    if !target_path.exists() {
        return Ok(("missing".to_owned(), "file missing".to_owned()));
    }
    let target_text = read_text(target_path)?;
    if normalize(&target_text) == normalize(source_text) {
        Ok(("ok".to_owned(), "content up to date".to_owned()))
    } else {
        Ok(("stale".to_owned(), "content differs".to_owned()))
    }
}

fn normalize(content: &str) -> String {
    let mut lines = content.trim().lines().collect::<Vec<_>>();
    if lines
        .last()
        .is_some_and(|line| line.trim() == LEGACY_METADATA)
    {
        lines.pop();
    }
    lines.join("\n").trim().to_owned()
}

fn render(source_text: &str) -> String {
    format!("{}\n", normalize(source_text))
}

fn read_text(path: &Path) -> Result<String> {
    fs::read_to_string(path).with_context(|| format!("read text file {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_legacy_metadata() {
        let content = format!("hello\n{LEGACY_METADATA}\n");
        assert_eq!(normalize(&content), "hello");
    }

    #[test]
    fn renders_single_trailing_newline() {
        assert_eq!(render("hello\n\n"), "hello\n");
    }

    #[test]
    fn syncs_source_to_nested_target() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("agents-template.md");
        let target = root.path().join("runtime/AGENTS.md");
        fs::write(&source, "instructions\n\n").unwrap();

        sync(&source, &target).unwrap();

        assert_eq!(fs::read_to_string(target).unwrap(), "instructions\n");
    }
}
