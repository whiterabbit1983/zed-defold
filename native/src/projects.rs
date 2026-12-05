use anyhow::{bail, Context, Result};
use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

const MAX_ENTRIES: usize = 50_000;
const MAX_DEPTH: usize = 64;
const OPEN_PROJECT: &str = "Open the intended Defold project as a separate worktree.";

fn ignored(name: &OsStr) -> bool {
    [
        ".git",
        ".internal",
        ".defold",
        "defold-cache",
        ".cache",
        "cache",
        "caches",
        "__pycache__",
        "build",
        "target",
        "node_modules",
    ]
    .iter()
    .any(|s| name.eq_ignore_ascii_case(s))
}

/// Returns the directory containing game.project, not the marker itself.
/// Never select a candidate from an incomplete or ambiguous nested scan.
pub fn discover(worktree: &Path) -> Result<Option<PathBuf>> {
    let worktree = std::path::absolute(worktree)?;
    if !fs::symlink_metadata(&worktree)
        .with_context(|| format!("Cannot inspect worktree {}", worktree.display()))?
        .is_dir()
    {
        bail!("Worktree is not a real directory: {}", worktree.display());
    }
    // Resolve platform aliases in the supplied path (e.g. /var on macOS)
    // before walking upward, so ancestors are those of the actual worktree.
    let worktree = dunce::canonicalize(worktree)?;
    for dir in worktree.ancestors() {
        let marker = dir.join("game.project");
        match fs::symlink_metadata(&marker) {
            Ok(m) if m.is_file() => return Ok(Some(dir.to_owned())),
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => {
                return Err(e).with_context(|| format!("Cannot inspect {}", marker.display()))
            }
        }
    }
    search_inside(&worktree, MAX_ENTRIES, MAX_DEPTH)
}

fn open(dir: &Path) -> Result<fs::ReadDir> {
    fs::read_dir(dir).with_context(|| format!("Cannot search {}. {OPEN_PROJECT}", dir.display()))
}

fn search_inside(root: &Path, budget: usize, depth: usize) -> Result<Option<PathBuf>> {
    // Stream entries instead of collecting a potentially enormous directory.
    let mut stack = vec![(root.to_owned(), open(root)?)];
    let mut remaining = budget;
    let mut found: Option<PathBuf> = None;
    while let Some((dir, entries)) = stack.last_mut() {
        let Some(entry) = entries.next() else {
            stack.pop();
            continue;
        };
        if remaining == 0 {
            bail!("Project search exceeded {budget} entries. {OPEN_PROJECT}");
        }
        remaining -= 1;
        let entry =
            entry.with_context(|| format!("Cannot list {}. {OPEN_PROJECT}", dir.display()))?;
        let name = entry.file_name();
        if ignored(&name) {
            continue;
        }
        // Unlike metadata() on a path, file_type() does not follow links.
        let ty = entry.file_type().with_context(|| {
            format!("Cannot inspect {}. {OPEN_PROJECT}", entry.path().display())
        })?;
        if ty.is_file() && name == "game.project" {
            if let Some(other) = found {
                bail!(
                    "Multiple Defold projects: {} and {}. {OPEN_PROJECT}",
                    other.display(),
                    dir.display()
                );
            }
            found = Some(dir.clone());
        } else if ty.is_dir() {
            if stack.len() > depth {
                bail!("Project search exceeded a depth of {depth} directories. {OPEN_PROJECT}");
            }
            let path = entry.path();
            let children = open(&path)?;
            stack.push((path, children));
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(path: &Path) -> Result<()> {
        fs::create_dir_all(path)?;
        Ok(fs::write(path.join("game.project"), "")?)
    }

    #[test]
    fn root_then_nearest_ancestor_before_descendants() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let outer = dunce::canonicalize(tmp.path())?;
        let inner = outer.join("inner");
        let work = inner.join("src");
        for path in [&outer, &inner, &work.join("nested")] {
            project(path)?;
        }
        assert_eq!(discover(&inner)?, Some(inner.clone()));
        assert_eq!(discover(&work)?, Some(inner));
        Ok(())
    }

    #[test]
    fn ignore_generated_directories_but_find_a_nested_project() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = dunce::canonicalize(tmp.path())?;
        for skip in [
            ".git",
            "build",
            ".internal",
            ".cache",
            "defold-cache",
            "node_modules",
        ] {
            project(&root.join(skip).join("fake"))?;
        }
        assert_eq!(discover(&root)?, None);
        let game = root.join("examples/game");
        project(&game)?;
        assert_eq!(discover(&root)?, Some(game.clone()));
        project(&game.join("another"))?;
        let msg = discover(&root).unwrap_err().to_string();
        assert!(msg.contains("Multiple Defold projects") && msg.contains("worktree"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn skip_directory_links_marker_links_and_cycles() -> Result<()> {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("work");
        let external = tmp.path().join("external");
        fs::create_dir(&root)?;
        project(&external)?;
        symlink(&external, root.join("alias"))?;
        symlink(&root, root.join("cycle"))?;
        symlink(external.join("game.project"), root.join("game.project"))?;
        assert_eq!(discover(&root)?, None);
        assert!(discover(&root.join("alias")).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_subtree_does_not_produce_a_partial_match() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir()?;
        project(&tmp.path().join("visible"))?;
        let private = tmp.path().join("private");
        project(&private)?;
        let original = fs::metadata(&private)?.permissions();
        fs::set_permissions(&private, fs::Permissions::from_mode(0o000))?;
        let denied = fs::read_dir(&private).is_err(); // root can bypass mode bits
        let result = discover(tmp.path());
        fs::set_permissions(&private, original)?;
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains(if denied {
            "Cannot search"
        } else {
            "Multiple Defold projects"
        }));
        Ok(())
    }

    #[test]
    fn incomplete_scans_are_errors_not_partial_matches() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        project(root)?;
        fs::write(root.join("extra"), "")?;
        assert!(search_inside(root, 1, 10)
            .unwrap_err()
            .to_string()
            .contains("entries"));
        fs::create_dir_all(root.join("a/b"))?;
        assert!(search_inside(root, 10, 1)
            .unwrap_err()
            .to_string()
            .contains("depth"));
        assert!(discover(&root.join("absent")).is_err());
        Ok(())
    }
}
