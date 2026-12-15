//! `hearth skills install`: copies the Hearth skills for coding agents (Agent Skills format) into
//! `~/.claude/skills` or, with `--project`, `./.claude/skills`. They are built into the binary, so
//! no checkout is needed.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// `(skill folder, file, contents)`.
const SKILLS: &[(&str, &str, &str)] = &[
    (
        "hearth-setup",
        "SKILL.md",
        include_str!("../../../plugins/testzeus-hearth/skills/hearth-setup/SKILL.md"),
    ),
    (
        "hearth-connect-tests",
        "SKILL.md",
        include_str!("../../../plugins/testzeus-hearth/skills/hearth-connect-tests/SKILL.md"),
    ),
    (
        "hearth-debug-session",
        "SKILL.md",
        include_str!("../../../plugins/testzeus-hearth/skills/hearth-debug-session/SKILL.md"),
    ),
    (
        "hearth-devices",
        "SKILL.md",
        include_str!("../../../plugins/testzeus-hearth/skills/hearth-devices/SKILL.md"),
    ),
];

pub fn target_dir(project: bool) -> PathBuf {
    if project {
        return PathBuf::from(".claude").join("skills");
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".claude").join("skills")
}

pub fn install(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut written = Vec::new();
    for (skill, file, body) in SKILLS {
        let folder = dir.join(skill);
        std::fs::create_dir_all(&folder)
            .with_context(|| format!("cannot create {}", folder.display()))?;
        let path = folder.join(file);
        std::fs::write(&path, body).with_context(|| format!("cannot write {}", path.display()))?;
        written.push(path);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_skill_has_front_matter_with_name_and_description() {
        for (skill, _, body) in SKILLS {
            assert!(body.starts_with("---\n"), "{skill} has no front matter");
            assert!(
                body.contains(&format!("name: {skill}")),
                "{skill} name does not match its folder"
            );
            assert!(
                body.contains("\ndescription:"),
                "{skill} has no description"
            );
        }
    }

    #[test]
    fn installs_into_a_folder() {
        let dir = std::env::temp_dir().join(format!("hearth-skills-test-{}", std::process::id()));
        let files = install(&dir).unwrap();
        assert_eq!(files.len(), SKILLS.len());
        assert!(dir.join("hearth-setup/SKILL.md").exists());
        std::fs::remove_dir_all(dir).ok();
    }
}
