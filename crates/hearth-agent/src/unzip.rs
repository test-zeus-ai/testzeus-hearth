//! Unpacks uploaded zips without letting them write outside the target folder.
//!
//! Refused: absolute paths, `..`, symlinks that point outside the folder (or to an absolute
//! path), more than [`MAX_ENTRIES`] entries and more than [`MAX_TOTAL`] bytes unpacked.

use std::fs;
use std::io::{self, Read as _};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};

pub const MAX_ENTRIES: usize = 100_000;
pub const MAX_TOTAL: u64 = 8 * 1024 * 1024 * 1024;

/// Unpacks `zip` into `dest` (created if missing).
pub fn extract(zip: &Path, dest: &Path) -> Result<()> {
    let file = fs::File::open(zip).with_context(|| format!("opening {}", zip.display()))?;
    let mut archive = zip::ZipArchive::new(file).context("not a zip file")?;
    if archive.len() > MAX_ENTRIES {
        bail!("zip has {} entries; at most {MAX_ENTRIES}", archive.len());
    }
    fs::create_dir_all(dest)?;
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let name = entry
            .name()
            .context("zip entry name is not valid")?
            .into_owned();
        let rel = safe_relative(&name)?;
        let out = dest.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)?;
        }
        if entry.is_symlink() {
            let mut target = String::new();
            entry.read_to_string(&mut target)?;
            check_link(&rel, &target)?;
            make_symlink(&target, &out)?;
            continue;
        }
        total += entry.size();
        if total > MAX_TOTAL {
            bail!("zip unpacks to more than {MAX_TOTAL} bytes");
        }
        // A symlink created earlier must not redirect this write.
        refuse_symlinked_parent(dest, &rel)?;
        let mut f =
            fs::File::create(&out).with_context(|| format!("creating {}", out.display()))?;
        let size = entry.size();
        let written = io::copy(&mut (&mut entry).take(size + 1), &mut f)?;
        if written != size {
            bail!("{} is not the size the zip says", rel.display());
        }
        if let Some(mode) = entry.unix_mode() {
            set_mode(&out, mode & 0o755)?;
        }
    }
    Ok(())
}

/// A path inside the archive turned into a safe relative path.
pub fn safe_relative(name: &str) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for comp in Path::new(name).components() {
        match comp {
            Component::Normal(c) => out.push(c),
            Component::CurDir => {}
            _ => bail!("unsafe path in zip: {name}"),
        }
    }
    if out.as_os_str().is_empty() {
        bail!("empty path in zip");
    }
    Ok(out)
}

/// A symlink at `link` (relative to the root) pointing at `target` must stay inside the root.
pub fn check_link(link: &Path, target: &str) -> Result<()> {
    let target_path = Path::new(target);
    if target.is_empty() || target_path.is_absolute() {
        bail!("symlink {} points outside the app", link.display());
    }
    let mut depth: i64 = link.components().count() as i64 - 1;
    for comp in target_path.components() {
        match comp {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir => depth -= 1,
            _ => bail!("symlink {} points outside the app", link.display()),
        }
        if depth < 0 {
            bail!("symlink {} points outside the app", link.display());
        }
    }
    Ok(())
}

fn refuse_symlinked_parent(root: &Path, rel: &Path) -> Result<()> {
    let mut at = root.to_path_buf();
    if let Some(parent) = rel.parent() {
        for comp in parent.components() {
            at.push(comp);
            if fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink()) {
                bail!("zip writes through a symlink at {}", rel.display());
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn make_symlink(target: &str, link: &Path) -> Result<()> {
    std::os::unix::fs::symlink(target, link)
        .with_context(|| format!("creating symlink {}", link.display()))
}

#[cfg(not(unix))]
fn make_symlink(_target: &str, link: &Path) -> Result<()> {
    bail!("symlinks are not supported here: {}", link.display())
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o600))?;
    Ok(())
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> Result<()> {
    Ok(())
}

/// The single `.app` bundle inside an unpacked folder (at the top or one level down, e.g.
/// `Payload/Foo.app`).
pub fn find_app_bundle(root: &Path) -> Result<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if is_app_dir(&path) {
            found.push(path);
        } else if path.is_dir() && !is_symlink(&path) {
            for inner in fs::read_dir(&path)? {
                let inner = inner?.path();
                if is_app_dir(&inner) {
                    found.push(inner);
                }
            }
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => bail!("the zip has no .app bundle"),
        n => bail!("the zip has {n} .app bundles; upload exactly one"),
    }
}

fn is_app_dir(p: &Path) -> bool {
    p.extension().is_some_and(|e| e == "app") && p.is_dir() && !is_symlink(p)
}

fn is_symlink(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

#[cfg(test)]
#[path = "unzip_tests.rs"]
mod tests;
