pub(crate) mod tui;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use walkdir::{DirEntry, WalkDir};

use crate::config::{NamedPath, expand_path};

const UPSTREAM_LOCAL_FOLDER: &str = "matt-pocock";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SkillSet {
    pub root: PathBuf,
    pub skills: BTreeMap<String, PathBuf>,
    pub duplicates: BTreeMap<String, Vec<String>>,
    pub exists: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TableRow {
    pub skill: String,
    pub folder: String,
    pub source_path: Option<PathBuf>,
    pub target_paths: BTreeMap<String, PathBuf>,
    pub cells: Vec<String>,
    pub origin: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Skills {
    source_path: PathBuf,
    upstream_source_paths: Vec<NamedPath>,
    target_paths: Vec<NamedPath>,
    use_frontmatter_name: bool,
    source: SkillSet,
    upstream_sources: Vec<(String, SkillSet)>,
    targets: Vec<(String, SkillSet)>,
}

impl Skills {
    pub(crate) fn load(
        source_path: PathBuf,
        upstream_source_paths: Vec<NamedPath>,
        target_paths: Vec<NamedPath>,
        use_frontmatter_name: bool,
    ) -> Result<Self> {
        let source = collect(&source_path, use_frontmatter_name)?;
        let upstream_sources = collect_named(&upstream_source_paths, use_frontmatter_name)?;
        let targets = collect_named(&target_paths, use_frontmatter_name)?;
        Ok(Self {
            source_path,
            upstream_source_paths,
            target_paths,
            use_frontmatter_name,
            source,
            upstream_sources,
            targets,
        })
    }

    pub(crate) fn source(&self) -> &SkillSet {
        &self.source
    }

    pub(crate) fn targets(&self) -> &[(String, SkillSet)] {
        &self.targets
    }

    pub(crate) fn upstream_sources(&self) -> &[(String, SkillSet)] {
        &self.upstream_sources
    }

    pub(crate) fn local_rows(&self) -> Result<(Vec<String>, Vec<TableRow>)> {
        local_rows(&self.source, &self.targets)
    }

    pub(crate) fn upstream_rows(&self) -> Result<(Vec<String>, Vec<TableRow>)> {
        upstream_rows(&self.source, &self.upstream_sources, UPSTREAM_LOCAL_FOLDER)
    }

    pub(crate) fn copy(
        &mut self,
        row: &TableRow,
        target_name: &str,
        overwrite: bool,
    ) -> Result<PathBuf> {
        let source = row
            .source_path
            .as_deref()
            .with_context(|| format!("skill has no source: {}", row.skill))?;
        let target = self
            .targets
            .iter()
            .find(|(name, _)| name == target_name)
            .with_context(|| format!("unknown skill target: {target_name}"))?;
        let destination = target.1.root.join(&row.skill);
        replace_directory(source, &destination, overwrite)?;
        self.reload()?;
        Ok(destination)
    }

    pub(crate) fn copy_upstream(&mut self, row: &TableRow, overwrite: bool) -> Result<PathBuf> {
        let source = row
            .source_path
            .as_deref()
            .with_context(|| format!("upstream skill has no source: {}", row.skill))?;
        let destination = self.local_upstream_copy_path(&row.skill);
        replace_directory(source, &destination, overwrite)?;
        self.reload()?;
        Ok(destination)
    }

    pub(crate) fn delete(&mut self, row: &TableRow, target_name: &str) -> Result<PathBuf> {
        let target = self
            .targets
            .iter()
            .find(|(name, _)| name == target_name)
            .with_context(|| format!("unknown skill target: {target_name}"))?;
        let destination = row
            .target_paths
            .get(target_name)
            .cloned()
            .unwrap_or_else(|| target_path(&target.1, &row.skill));
        if !destination.exists() && !destination.is_symlink() {
            bail!("skill does not exist: {}", destination.display());
        }
        remove_path(&destination)?;
        self.reload()?;
        Ok(destination)
    }

    pub(crate) fn upstream_skill_path(&self, skill: &str) -> Option<PathBuf> {
        self.upstream_sources
            .iter()
            .find_map(|(_, source)| source_path(source, skill))
    }

    pub(crate) fn local_upstream_copy_path(&self, skill: &str) -> PathBuf {
        self.source.root.join(UPSTREAM_LOCAL_FOLDER).join(skill)
    }

    pub(crate) fn reload(&mut self) -> Result<()> {
        self.source = collect(&self.source_path, self.use_frontmatter_name)?;
        self.upstream_sources =
            collect_named(&self.upstream_source_paths, self.use_frontmatter_name)?;
        self.targets = collect_named(&self.target_paths, self.use_frontmatter_name)?;
        Ok(())
    }
}

fn collect_named(
    paths: &[NamedPath],
    use_frontmatter_name: bool,
) -> Result<Vec<(String, SkillSet)>> {
    paths
        .iter()
        .map(|target| {
            collect(&target.path, use_frontmatter_name).map(|skills| (target.name.clone(), skills))
        })
        .collect()
}

fn replace_directory(source: &Path, destination: &Path, overwrite: bool) -> Result<()> {
    if destination.exists() || destination.is_symlink() {
        if !overwrite {
            bail!("destination already exists: {}", destination.display());
        }
        remove_path(destination)?;
    } else if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create target directory {}", parent.display()))?;
    }
    copy_directory(source, destination)
}

pub fn collect(root: &Path, use_frontmatter_name: bool) -> Result<SkillSet> {
    let root = expand_path(root)?;
    if !root.exists() {
        return Ok(SkillSet {
            root,
            skills: BTreeMap::new(),
            duplicates: BTreeMap::new(),
            exists: false,
        });
    }

    let mut skills: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut duplicates = BTreeMap::<String, Vec<String>>::new();
    let entries = WalkDir::new(&root)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|entry| !is_hidden(entry));

    for entry in entries {
        let entry = entry.with_context(|| format!("walk skill directory {}", root.display()))?;
        if !entry.file_type().is_file() || entry.file_name() != OsStr::new("SKILL.md") {
            continue;
        }
        let skill_file = entry.path();
        let Some(parent) = skill_file.parent() else {
            continue;
        };
        let name = if use_frontmatter_name {
            read_frontmatter_name(skill_file)?.unwrap_or_else(|| {
                parent
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            })
        } else {
            parent
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        };
        let relative = parent
            .strip_prefix(&root)
            .with_context(|| format!("resolve skill path {}", parent.display()))?
            .to_path_buf();
        if let Some(existing) = skills.get(&name) {
            duplicates
                .entry(name)
                .or_insert_with(|| vec![path_string(existing)])
                .push(path_string(&relative));
        } else {
            skills.insert(name, relative);
        }
    }

    Ok(SkillSet {
        root,
        skills,
        duplicates,
        exists: true,
    })
}

pub fn directories_equal(left: &Path, right: &Path) -> Result<bool> {
    Ok(snapshot(left)? == snapshot(right)?)
}

pub fn source_path(source: &SkillSet, skill: &str) -> Option<PathBuf> {
    source
        .skills
        .get(skill)
        .map(|relative| source.root.join(relative))
}

pub fn target_path(target: &SkillSet, skill: &str) -> PathBuf {
    target
        .skills
        .get(skill)
        .map(|relative| target.root.join(relative))
        .unwrap_or_else(|| target.root.join(skill))
}

pub fn local_rows(
    source: &SkillSet,
    targets: &[(String, SkillSet)],
) -> Result<(Vec<String>, Vec<TableRow>)> {
    let mut headers = vec!["Skill".to_owned(), "Folder".to_owned()];
    headers.extend(targets.iter().map(|(name, _)| name.clone()));
    let mut rows = Vec::new();

    for (skill, folder) in &source.skills {
        let source_path = source.root.join(folder);
        let mut target_paths = BTreeMap::new();
        let mut cells = vec![skill.clone(), path_string(folder)];
        for (name, target) in targets {
            let path = target_path(target, skill);
            let status = if target.skills.contains_key(skill) {
                if directories_equal(&source_path, &path)? {
                    "ok"
                } else {
                    "stale"
                }
            } else {
                "missing"
            };
            target_paths.insert(name.clone(), path);
            cells.push(status.to_owned());
        }
        rows.push(TableRow {
            skill: skill.clone(),
            folder: path_string(folder),
            source_path: Some(source_path),
            target_paths,
            cells,
            origin: "local".to_owned(),
        });
    }

    let source_names = source.skills.keys().cloned().collect::<BTreeSet<_>>();
    let target_names = targets
        .iter()
        .flat_map(|(_, target)| target.skills.keys().cloned())
        .collect::<BTreeSet<_>>();
    for skill in target_names.difference(&source_names) {
        let folders = targets
            .iter()
            .filter_map(|(name, target)| {
                target
                    .skills
                    .get(skill)
                    .map(|folder| format!("{name}:{}", path_string(folder)))
            })
            .collect::<Vec<_>>();
        let mut target_paths = BTreeMap::new();
        let mut cells = vec![skill.clone(), folders.join(", ")];
        for (name, target) in targets {
            if target.skills.contains_key(skill) {
                target_paths.insert(name.clone(), target_path(target, skill));
                cells.push("extra".to_owned());
            } else {
                cells.push("-".to_owned());
            }
        }
        rows.push(TableRow {
            skill: skill.clone(),
            folder: folders.join(", "),
            source_path: None,
            target_paths,
            cells,
            origin: "runtime".to_owned(),
        });
    }
    Ok((headers, rows))
}

pub fn upstream_rows(
    source: &SkillSet,
    upstream_sources: &[(String, SkillSet)],
    local_folder: &str,
) -> Result<(Vec<String>, Vec<TableRow>)> {
    let headers = vec!["Skill".to_owned(), "Folder".to_owned(), "Local".to_owned()];
    let mut rows = Vec::new();
    for (upstream_name, upstream) in upstream_sources {
        for (skill, folder) in &upstream.skills {
            let source_path = upstream.root.join(folder);
            let local_path = source.root.join(local_folder).join(skill);
            let status = if local_path.exists() || local_path.is_symlink() {
                if directories_equal(&source_path, &local_path)? {
                    "ok"
                } else {
                    "stale"
                }
            } else {
                "missing"
            };
            rows.push(TableRow {
                skill: skill.clone(),
                folder: format!("upstream/{upstream_name}/{}", path_string(folder)),
                source_path: Some(source_path),
                target_paths: BTreeMap::from([("Local".to_owned(), local_path)]),
                cells: vec![
                    skill.clone(),
                    format!("upstream/{upstream_name}/{}", path_string(folder)),
                    status.to_owned(),
                ],
                origin: "upstream".to_owned(),
            });
        }
    }
    Ok((headers, rows))
}

pub fn copy_directory(source: &Path, destination: &Path) -> Result<()> {
    if destination.exists() || destination.is_symlink() {
        bail!("destination already exists: {}", destination.display());
    }
    fs::create_dir_all(destination)
        .with_context(|| format!("create destination {}", destination.display()))?;
    for entry in WalkDir::new(source).follow_links(false).sort_by_file_name() {
        let entry = entry.with_context(|| format!("walk source {}", source.display()))?;
        let relative = entry
            .path()
            .strip_prefix(source)
            .with_context(|| format!("resolve source path {}", entry.path().display()))?;
        if relative.as_os_str().is_empty() {
            continue;
        }
        let target = destination.join(relative);
        if entry.file_type().is_symlink() {
            bail!(
                "symlink inside skill directory is not supported: {}",
                entry.path().display()
            );
        }
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)
                .with_context(|| format!("create directory {}", target.display()))?;
        } else if entry.file_type().is_file() {
            fs::copy(entry.path(), &target).with_context(|| {
                format!("copy {} to {}", entry.path().display(), target.display())
            })?;
        }
    }
    Ok(())
}

pub fn remove_path(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("read path metadata {}", path.display()))?;
    if metadata.file_type().is_symlink() || metadata.is_file() {
        fs::remove_file(path).with_context(|| format!("remove file {}", path.display()))
    } else {
        fs::remove_dir_all(path).with_context(|| format!("remove directory {}", path.display()))
    }
}

fn snapshot(root: &Path) -> Result<Option<Vec<(String, blake3::Hash)>>> {
    if !root.is_dir() {
        return Ok(None);
    }
    let mut snapshot = Vec::new();
    for entry in WalkDir::new(root).follow_links(false).sort_by_file_name() {
        let entry = entry.with_context(|| format!("walk directory {}", root.display()))?;
        if entry.file_type().is_symlink() {
            bail!(
                "symlink inside skill directory is not supported: {}",
                entry.path().display()
            );
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let relative = entry
            .path()
            .strip_prefix(root)
            .with_context(|| format!("resolve relative path {}", entry.path().display()))?;
        snapshot.push((path_string(relative), file_hash(entry.path())?));
    }
    snapshot.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(Some(snapshot))
}

fn file_hash(path: &Path) -> Result<blake3::Hash> {
    let file = File::open(path).with_context(|| format!("open file {}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut hasher = blake3::Hasher::new();
    hasher
        .update_reader(&mut reader)
        .with_context(|| format!("hash file {}", path.display()))?;
    Ok(hasher.finalize())
}

fn read_frontmatter_name(path: &Path) -> Result<Option<String>> {
    let content = fs::read_to_string(path)
        .with_context(|| format!("read skill frontmatter {}", path.display()))?;
    let mut lines = content.lines();
    if lines.next().map(str::trim) != Some("---") {
        return Ok(None);
    }
    for line in lines {
        let line = line.trim();
        if line == "---" {
            return Ok(None);
        }
        if let Some(name) = line.strip_prefix("name:") {
            return Ok(Some(name.trim().trim_matches(['\"', '\'']).to_owned()));
        }
    }
    Ok(None)
}

fn is_hidden(entry: &DirEntry) -> bool {
    entry.depth() > 0
        && entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with('.'))
}

fn path_string(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn ignores_nested_hidden_directories() {
        let root = tempdir().unwrap();
        fs::create_dir_all(root.path().join("visible")).unwrap();
        fs::write(root.path().join("visible/SKILL.md"), "visible").unwrap();
        fs::create_dir_all(root.path().join(".hidden")).unwrap();
        fs::write(root.path().join(".hidden/SKILL.md"), "hidden").unwrap();

        let skills = collect(root.path(), false).unwrap();

        assert_eq!(skills.skills.len(), 1);
        assert!(skills.skills.contains_key("visible"));
    }

    #[test]
    fn detects_directory_changes() {
        let root = tempdir().unwrap();
        let left = root.path().join("left");
        let right = root.path().join("right");
        fs::create_dir_all(&left).unwrap();
        fs::create_dir_all(&right).unwrap();
        fs::write(left.join("SKILL.md"), "same").unwrap();
        fs::write(right.join("SKILL.md"), "same").unwrap();
        assert!(directories_equal(&left, &right).unwrap());

        fs::write(right.join("SKILL.md"), "changed").unwrap();
        assert!(!directories_equal(&left, &right).unwrap());
    }

    #[test]
    fn copies_and_removes_directory() {
        let root = tempdir().unwrap();
        let source = root.path().join("source");
        let destination = root.path().join("target/nested");
        fs::create_dir_all(source.join("references")).unwrap();
        fs::write(source.join("SKILL.md"), "skill").unwrap();
        fs::write(source.join("references/example.md"), "example").unwrap();

        copy_directory(&source, &destination).unwrap();

        assert!(directories_equal(&source, &destination).unwrap());
        remove_path(&destination).unwrap();
        assert!(!destination.exists());
    }

    #[test]
    fn mutates_target_through_skills() {
        let root = tempdir().unwrap();
        let source = root.path().join("Skills");
        let skill = source.join("example");
        let runtime = root.path().join("runtime");
        fs::create_dir_all(&skill).unwrap();
        fs::write(skill.join("SKILL.md"), "first").unwrap();
        let mut skills = Skills::load(
            source,
            Vec::new(),
            vec![NamedPath {
                name: "Runtime".to_owned(),
                path: runtime.clone(),
            }],
            false,
        )
        .unwrap();

        let row = skills.local_rows().unwrap().1.remove(0);
        skills.copy(&row, "Runtime", false).unwrap();
        assert_eq!(
            fs::read_to_string(runtime.join("example/SKILL.md")).unwrap(),
            "first"
        );

        let row = skills.local_rows().unwrap().1.remove(0);
        skills.delete(&row, "Runtime").unwrap();
        assert!(!runtime.join("example").exists());
    }
}
