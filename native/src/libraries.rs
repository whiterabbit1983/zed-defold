//! Offline LuaLS library generation from project files and installed Defold ZIPs.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
};
use tempfile::NamedTempFile;
use walkdir::WalkDir;
use zip::ZipArchive;

const STATE: &str = ".defold-index-v1.json";
const LIMIT: u64 = 16 * 1024 * 1024;
type Manifest = BTreeMap<String, Value>;

fn signature(m: &Metadata) -> Value {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let ns = |s: i64, n| s.saturating_mul(1_000_000_000).saturating_add(n);
        json!([
            ns(m.mtime(), m.mtime_nsec()),
            ns(m.ctime(), m.ctime_nsec()),
            m.len(),
            m.ino()
        ])
    }
    #[cfg(not(unix))]
    {
        let ns = |t: io::Result<std::time::SystemTime>| -> Option<u64> {
            t.ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_nanos()
                .try_into()
                .ok()
        };
        json!([ns(m.modified()), ns(m.created()), m.len(), 0])
    }
}

fn safe(name: &str) -> bool {
    name.split('/').all(|part| {
        let stem = part.split('.').next().unwrap().to_ascii_uppercase();
        !part.is_empty()
            && !part.ends_with(['.', ' '])
            && !part.chars().any(|c| c < ' ' || "\\:<>\"|?*".contains(c))
            && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            && !["COM", "LPT"].iter().any(|p| {
                stem.strip_prefix(p)
                    .is_some_and(|s| matches!(s.as_bytes(), [b'1'..=b'9']))
            })
    })
}

fn read_limited(r: impl Read, len: u64) -> Result<Vec<u8>> {
    ensure!(len <= LIMIT, "file exceeds index size limit");
    let mut bytes = Vec::new();
    r.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= LIMIT, "file exceeds index size limit");
    Ok(bytes)
}
fn read_file(p: &Path) -> Result<Vec<u8>> {
    let f = File::open(p)?;
    let len = f.metadata()?.len();
    read_limited(f, len)
}
fn utf8(data: &[u8]) -> Result<&str> {
    Ok(std::str::from_utf8(
        data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data),
    )?)
}

#[derive(Default)]
struct Project {
    deps: Vec<String>,
    exports: HashSet<String>,
}
fn project(data: &[u8]) -> Result<Project> {
    let mut section = "";
    let (mut deps, mut exports) = (BTreeMap::new(), BTreeMap::new());
    for line in utf8(data)?.lines().map(str::trim) {
        if let Some(s) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = s;
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, index) = match key.trim().split_once('#') {
            Some((k, i)) if !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit()) => {
                let digits = i.trim_start_matches('0');
                (k, Some((digits.len(), digits)))
            }
            Some(_) => continue,
            None => (key.trim(), None),
        };
        match (section, key) {
            ("project", "dependencies") => {
                deps.insert(
                    index,
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .collect::<Vec<_>>(),
                );
            }
            ("library", "include_dirs") => {
                exports.insert(
                    index,
                    value
                        .split(|c: char| c == ',' || c.is_whitespace())
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .collect::<Vec<_>>(),
                );
            }
            _ => (),
        }
    }
    Ok(Project {
        deps: deps.into_values().flatten().collect(),
        exports: exports.into_values().flatten().collect(),
    })
}
struct Archive {
    deps: Vec<String>,
    files: Vec<(usize, String, String)>,
}
fn open_zip(p: &Path) -> Result<ZipArchive<File>> {
    Ok(ZipArchive::new(File::open(p)?)?)
}
// Windows timestamps can remain identical when Defold replaces a ZIP. Hash
// only the central directory and trailer (names, offsets, sizes and CRCs).
#[cfg(any(windows, test))]
fn directory_digest(p: &Path) -> Result<String> {
    use std::io::{Seek, SeekFrom};
    let zip = open_zip(p)?;
    let start = zip.central_directory_start();
    let mut file = zip.into_inner();
    file.seek(SeekFrom::Start(start))?;
    let mut hash = Sha1::new();
    io::copy(&mut file, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}
fn archive_signature(p: &Path) -> Result<Value> {
    let sig = signature(&fs::metadata(p)?);
    #[cfg(windows)]
    let sig = json!([sig, directory_digest(p)?]);
    Ok(sig)
}
fn archive(p: &Path) -> Result<Archive> {
    let mut z = open_zip(p)?;
    let (idx, prefix) = z
        .file_names()
        .enumerate()
        .find(|(_, s)| safe(s) && s.rsplit('/').next() == Some("game.project"))
        .map(|(i, s)| (i, s.strip_suffix("game.project").unwrap().to_owned()))
        .context("missing game.project")?;
    let entry = z.by_index(idx)?;
    let len = entry.size();
    let prj = project(&read_limited(entry, len)?)?;
    let files = z
        .file_names()
        .enumerate()
        .filter_map(|(i, s)| {
            let name = s.strip_prefix(&prefix)?;
            (safe(name)
                && (name.ends_with(".lua") || name.ends_with(".script_api"))
                && prj.exports.contains(name.split_once('/')?.0))
            .then(|| (i, name.to_owned(), s.to_owned()))
        })
        .collect();
    Ok(Archive {
        deps: prj.deps,
        files,
    })
}
fn digest(s: &[u8]) -> String {
    format!("{:x}", Sha1::digest(s))
}
fn archive_key(name: &str) -> Option<&str> {
    let (key, etag) = name.strip_suffix(".zip")?.split_once('-')?;
    let body = etag.trim_end_matches('=');
    (key.len() == 40
        && key
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && etag.len() - body.len() <= 2
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
    .then_some(key)
}
fn label<'a>(url: &'a str, key: &'a str) -> &'a str {
    // Never log a private URI, its credentials or query string.
    let public = url.split(['?', '#']).next().unwrap_or_default();
    let Some((_, address)) = public.split_once("://") else {
        return key;
    };
    if address.is_empty() || address.contains('@') || address.chars().any(char::is_control) {
        key
    } else {
        address
    }
}
fn maybe_meta(p: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(p) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn target(dest: &Path, name: &str) -> Result<PathBuf> {
    ensure!(
        safe(name) && name.ends_with(".lua"),
        "invalid output name: {name}"
    );
    let mut p = dest.to_path_buf();
    for part in name.split('/') {
        p.push(part);
        if let Some(m) = maybe_meta(&p)? {
            ensure!(!m.is_symlink(), "refusing symlink output: {name}");
        }
    }
    Ok(p)
}
fn atomic(p: &Path, data: &[u8], replace: bool) -> Result<()> {
    let parent = p.parent().context("missing parent")?;
    fs::create_dir_all(parent)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.write_all(data)?;
    if replace {
        tmp.persist(p)?;
    } else {
        tmp.persist_noclobber(p)?;
    }
    Ok(())
}
struct Outputs<'a> {
    dest: &'a Path,
    old: Manifest,
    current: Manifest,
    claimed: HashSet<String>,
    warnings: Vec<String>,
}
impl<'a> Outputs<'a> {
    fn load(dest: &'a Path) -> Result<Self> {
        let manifest = dest.join(STATE);
        let old = if let Some(m) = maybe_meta(&manifest)? {
            ensure!(m.is_file(), "refusing non-file index");
            let state: Value = serde_json::from_reader(File::open(&manifest)?)?;
            ensure!(
                state["generator"] == "defold-zed-helper",
                "refusing unowned index"
            );
            serde_json::from_value(state["files"].clone())?
        } else {
            Manifest::new()
        };
        Ok(Self {
            dest,
            old,
            current: Manifest::new(),
            claimed: HashSet::new(),
            warnings: Vec::new(),
        })
    }

    fn emit(&mut self, name: &str, mut src: Vec<Value>, read: impl FnOnce() -> Result<Vec<u8>>) {
        let api = name.ends_with(".script_api");
        let out = if api {
            format!("{name}.lua")
        } else {
            name.to_string()
        };
        if !self.claimed.insert(out.clone()) {
            return;
        }
        let result = (|| -> Result<()> {
            if api {
                static VERSION: OnceLock<String> = OnceLock::new();
                src.push(json!(
                    VERSION.get_or_init(|| digest(include_bytes!("script_api.rs")))
                ));
            }
            let p = target(self.dest, &out)?;
            let meta = maybe_meta(&p)?;
            let prev = self.old.get(&out);
            if let Some(m) = &meta {
                ensure!(
                    m.is_file() && prev.is_some(),
                    "refusing to replace unowned file"
                );
                ensure!(
                    prev.and_then(|v| v.get(1)) == Some(&signature(m)),
                    "preserving changed output"
                );
                let same = json!([src, signature(m)]);
                if prev == Some(&same) {
                    self.current.insert(out, same);
                    return Ok(());
                }
            }
            let mut data = read()?;
            if api {
                data = crate::script_api::convert(utf8(&data)?)?.into_bytes();
            }
            atomic(&p, &data, meta.is_some())?;
            self.current
                .insert(out, json!([src, signature(&fs::metadata(p)?)]));
            Ok(())
        })();
        if let Err(e) = result {
            self.warnings.push(format!("{name}: {e:#}"));
        }
    }
    fn finish(mut self, path: &Path) -> Result<Vec<String>> {
        for (name, old) in &self.old {
            if self.current.contains_key(name) {
                continue;
            }
            let result = (|| -> Result<()> {
                let p = target(self.dest, name)?;
                let Some(m) = maybe_meta(&p)? else {
                    return Ok(());
                };
                // A user may have replaced a generated file. Relinquish ownership.
                if !m.is_file() || old.get(1) != Some(&signature(&m)) {
                    self.warnings
                        .push(format!("preserving changed output: {name}"));
                    return Ok(());
                }
                fs::remove_file(&p)?;
                for parent in p.ancestors().skip(1).take_while(|p| *p != self.dest) {
                    if fs::remove_dir(parent).is_err() {
                        break;
                    }
                }
                Ok(())
            })();
            if let Err(e) = result {
                self.warnings.push(e.to_string());
                self.current.insert(name.clone(), old.clone());
            }
        }
        if self.old != self.current {
            atomic(
                path,
                &serde_json::to_vec(
                    &json!({"generator":"defold-zed-helper", "files":self.current}),
                )?,
                path.exists(),
            )?;
        }
        Ok(self.warnings)
    }
}

/// Publish the flat Lua library returned by engine::resolve with the same
/// ownership checks as dependency stubs. None retires only owned outputs.
pub fn publish_engine(source: Option<&Path>, dest: &Path) -> Result<Vec<String>> {
    let mut out = Outputs::load(dest)?;
    if let Some(source) = source {
        for entry in source.read_dir()? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_file() && path.extension().is_some_and(|x| x == "lua") {
                let name = path
                    .file_name()
                    .unwrap()
                    .to_str()
                    .context("non-UTF8 engine output")?;
                out.emit(
                    name,
                    vec![json!(path), signature(&entry.metadata()?)],
                    || read_file(&path),
                );
            }
        }
    }
    out.finish(&dest.join(STATE))
}

#[derive(Default)]
pub struct Index {
    project: Option<(PathBuf, Value, Project)>,
    archives: HashMap<PathBuf, (Value, Archive)>,
}
impl Index {
    pub fn refresh(&mut self, root: &Path, dest: &Path) -> Result<Vec<String>> {
        let root = root.canonicalize()?;
        ensure!(
            !maybe_meta(dest)?.is_some_and(|m| m.is_symlink()),
            "refusing symlink destination"
        );
        fs::create_dir_all(dest)?;
        let dest = dest.canonicalize()?;
        ensure!(
            !root.starts_with(&dest),
            "library destination must not contain project"
        );
        let path = root.join("game.project");
        let metadata = path.symlink_metadata()?;
        ensure!(metadata.is_file(), "game.project must be a regular file");
        let sig = signature(&metadata);
        if !self
            .project
            .as_ref()
            .is_some_and(|(p, s, _)| p == &path && s == &sig)
        {
            self.project = Some((path.clone(), sig, project(&read_file(&path)?)?));
        }
        let mut queue = VecDeque::from(self.project.as_ref().unwrap().2.deps.clone());
        let manifest = dest.join(STATE);
        let mut out = Outputs::load(&dest)?;
        let mut apis = Vec::new();
        for item in WalkDir::new(&root)
            .sort_by_file_name()
            .into_iter()
            .filter_entry(|e| {
                let n = e.file_name().to_string_lossy();
                e.depth() == 0
                    || !e.file_type().is_dir()
                    || (e.path() != dest
                        && !n.starts_with('.')
                        && !matches!(&*n, "build" | "node_modules" | "__pycache__"))
            })
        {
            let e = match item {
                Ok(e) => e,
                Err(e) => {
                    out.warnings.push(e.to_string());
                    continue;
                }
            };
            if !e.file_type().is_file() {
                continue;
            }
            let p = e.path();
            let Some(relative) = p.strip_prefix(&root)?.to_str() else {
                out.warnings
                    .push(format!("skipping non-UTF-8 path: {}", p.display()));
                continue;
            };
            let rel = relative.replace(std::path::MAIN_SEPARATOR, "/");
            if rel.ends_with(".lua") {
                out.claimed.insert(rel);
            } else if rel.ends_with(".script_api") {
                apis.push((rel, p.to_owned()));
            }
        }
        for (rel, p) in apis {
            match fs::metadata(&p) {
                Ok(m) => out.emit(
                    &rel,
                    vec![json!(p.to_string_lossy()), signature(&m)],
                    || read_file(&p),
                ),
                Err(e) => out.warnings.push(format!("{rel}: {e}")),
            }
        }
        let mut paths = BTreeMap::<String, PathBuf>::new();
        let internal = root.join(".internal");
        let archives = internal.join("lib");
        for dir in [&internal, &archives] {
            if let Some(meta) = maybe_meta(dir)? {
                ensure!(meta.is_dir(), "refusing non-directory: {}", dir.display());
            } else {
                break;
            }
        }
        match fs::read_dir(&archives) {
            Ok(dir) => {
                for item in dir {
                    let e = item?;
                    let n = e.file_name();
                    if let Some(k) = n.to_str().and_then(archive_key) {
                        if e.file_type()?.is_file() {
                            let p = e.path();
                            let v = paths.entry(k.into()).or_insert_with(|| p.clone());
                            if p > *v {
                                *v = p;
                            }
                        }
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        let (mut seen, mut used) = (HashSet::new(), HashSet::new());
        while let Some(url) = queue.pop_front() {
            if !seen.insert(url.clone()) {
                continue;
            }
            let key = digest(url.as_bytes());
            let Some(p) = paths.get(&key) else {
                out.warnings.push(format!(
                    "Dependency {}: not cached; fetch libraries in Defold",
                    label(&url, &key)
                ));
                continue;
            };
            used.insert(p.clone());
            let result = (|| -> Result<()> {
                let sig = archive_signature(p)?;
                if !self.archives.get(p).is_some_and(|(s, _)| s == &sig) {
                    self.archives.insert(p.clone(), (sig.clone(), archive(p)?));
                }
                let a = &self.archives[p].1;
                queue.extend(a.deps.iter().cloned());
                let mut zip = None;
                for (idx, name, entry) in &a.files {
                    out.emit(
                        name,
                        vec![json!(p.to_string_lossy()), json!(entry), sig.clone()],
                        || {
                            if zip.is_none() {
                                zip = Some(open_zip(p)?);
                            }
                            let f = zip.as_mut().unwrap().by_index(*idx)?;
                            let len = f.size();
                            read_limited(f, len)
                        },
                    );
                }
                Ok(())
            })();
            if let Err(e) = result {
                out.warnings.push(format!(
                    "{}: {e:#}",
                    p.file_name().unwrap().to_string_lossy()
                ));
            }
        }
        self.archives.retain(|p, _| used.contains(p));
        out.finish(&manifest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::{tempdir, TempDir};
    use zip::{write::SimpleFileOptions, ZipWriter};
    const A: &str = "https://example.org/a/archive/1.zip";
    const B: &str = "https://example.org/b/archive/main.zip";
    const API: &str = "- name: sample_api\n  type: function\n";
    struct Fixture {
        _dir: TempDir,
        root: PathBuf,
        dest: PathBuf,
        index: Index,
    }
    #[cfg(unix)]
    #[test]
    fn refuse_linked_project_and_archive_inputs() -> Result<()> {
        use std::os::unix::fs::symlink;
        let mut f = Fixture::new()?;
        let outside = tempdir()?;
        let cache = f.root.join(".internal/lib");
        fs::remove_dir(&cache)?;
        symlink(outside.path(), &cache)?;
        assert!(f.index.refresh(&f.root, &f.dest).is_err());
        fs::remove_file(&cache)?;
        let project = f.root.join("game.project");
        let other = outside.path().join("game.project");
        fs::rename(&project, &other)?;
        symlink(&other, &project)?;
        assert!(f.index.refresh(&f.root, &f.dest).is_err());
        Ok(())
    }
    impl Fixture {
        fn new() -> Result<Self> {
            let dir = tempdir()?;
            let root = dir.path().canonicalize()?.join("project");
            fs::create_dir_all(root.join(".internal/lib"))?;
            let dest = root.join("generated");
            let f = Self {
                _dir: dir,
                root,
                dest,
                index: Index::default(),
            };
            f.project(&format!("[project]\ndependencies#0={A}"))?;
            Ok(f)
        }
        fn project(&self, text: &str) -> Result<()> {
            Ok(fs::write(self.root.join("game.project"), text)?)
        }
        fn archive(&self, url: &str, entries: &[(&str, &str)]) -> Result<PathBuf> {
            let p = self
                .root
                .join(".internal/lib")
                .join(format!("{}-ImV0YWci.zip", digest(url.as_bytes())));
            let mut z = ZipWriter::new(File::create(&p)?);
            for (name, text) in entries {
                z.start_file(
                    *name,
                    SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Deflated),
                )?;
                z.write_all(text.as_bytes())?;
            }
            z.finish()?;
            Ok(p)
        }
        fn refresh(&mut self) -> Result<Vec<String>> {
            self.index.refresh(&self.root, &self.dest)
        }
        fn ok(&mut self) -> Result<()> {
            assert_eq!(self.refresh()?, Vec::<String>::new());
            Ok(())
        }
        fn generated(&self, file: &str) -> Result<String> {
            Ok(fs::read_to_string(self.dest.join(file))?)
        }
    }
    #[test]
    fn graph_exports_and_conversion() -> Result<()> {
        let mut f = Fixture::new()?;
        let p = f.archive(
            A,
            &[
                (
                    "repo-v1/game.project",
                    &format!(
                        "[library]\ninclude_dirs= one, two  three\n[project]\ndependencies#0={B}"
                    ),
                ),
                ("repo-v1/one/api.script_api", API),
                ("repo-v1/two/sub/mod.lua", "return 1"),
                ("repo-v1/three/a.lua", ""),
                ("repo-v1/examples/n.lua", ""),
                ("repo-v1/ones/n.lua", ""),
                ("repo-v1/one/../../escape.lua", ""),
                ("outside/one/n.lua", ""),
            ],
        )?;
        f.archive(
            B,
            &[
                (
                    "game.project",
                    &format!("[library]\ninclude_dirs=four\n[project]\ndependencies={A}"),
                ),
                ("four/b.lua", "return 2"),
            ],
        )?;
        f.archive(
            "https://unused",
            &[
                ("game.project", "[library]\ninclude_dirs=old"),
                ("old/o.lua", ""),
            ],
        )?;
        fs::write(f.root.join("local.script_api"), API)?;
        fs::write(f.root.join("local.lua"), "return 0")?;
        fs::write(
            f.root.join(".internal/lib/dependencies.json"),
            r#"[{"url":"https://unused","payload-sha1":"x"}]"#,
        )?;
        f.ok()?;
        let state = Outputs::load(&f.dest)?.old;
        assert_eq!(
            state.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "four/b.lua",
                "local.script_api.lua",
                "one/api.script_api.lua",
                "three/a.lua",
                "two/sub/mod.lua"
            ]
        );
        for n in ["local.script_api.lua", "one/api.script_api.lua"] {
            assert!(f.generated(n)?.contains("function sample_api()"));
        }
        assert!(!f.root.join("escape.lua").exists());
        let before = signature(&fs::metadata(f.dest.join(STATE))?);
        let files_ptr = f.index.archives[&p].1.files.as_ptr();
        f.ok()?;
        assert_eq!(files_ptr, f.index.archives[&p].1.files.as_ptr());
        assert_eq!(before, signature(&fs::metadata(f.dest.join(STATE))?));
        Ok(())
    }
    #[test]
    fn removal_updates_and_project_priority() -> Result<()> {
        let mut f = Fixture::new()?;
        f.project(&format!(
            "[project]\ndependencies#10={B}\ndependencies#2={A}"
        ))?;
        for url in [A, B] {
            f.archive(
                url,
                &[
                    ("game.project", "[library]\ninclude_dirs=shared"),
                    ("shared/m.lua", url),
                ],
            )?;
        }
        f.ok()?;
        assert_eq!(f.generated("shared/m.lua")?, A);
        let local = f.root.join("shared/m.lua");
        fs::create_dir(local.parent().unwrap())?;
        fs::write(&local, "project version")?;
        f.ok()?;
        assert!(!f.dest.join("shared/m.lua").exists());
        fs::remove_file(local)?;
        f.project(&format!("[project]\ndependencies={B}"))?;
        f.ok()?;
        assert_eq!(f.generated("shared/m.lua")?, B);
        fs::write(f.dest.join("keep.lua"), "keep")?;
        f.project("[project]\n")?;
        f.index = Index::default();
        f.ok()?;
        assert!(!f.dest.join("shared").exists());
        assert_eq!(f.generated("keep.lua")?, "keep");
        Ok(())
    }
    #[test]
    fn missing_corrupt_and_repaired_cache() -> Result<()> {
        let mut f = Fixture::new()?;
        assert!(!f.refresh()?.is_empty());
        let p = f.archive(A, &[])?;
        fs::write(&p, b"bad")?;
        assert!(!f.refresh()?.is_empty());
        let mut previous_digest = None;
        let same_mtime =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        let mut size = None;
        for value in ["return 1", "return 2"] {
            f.archive(
                A,
                &[
                    ("game.project", "[library]\ninclude_dirs=ok"),
                    ("ok/init.lua", value),
                ],
            )?;
            let file = File::options().write(true).open(&p)?;
            file.set_modified(same_mtime)?;
            let len = file.metadata()?.len();
            drop(file);
            assert_eq!(*size.get_or_insert(len), len);
            let digest = directory_digest(&p)?;
            assert_ne!(previous_digest.as_ref(), Some(&digest));
            previous_digest = Some(digest);
            f.ok()?;
            assert_eq!(f.generated("ok/init.lua")?, value);
        }
        Ok(())
    }
    #[test]
    fn local_changes_and_missing_output() -> Result<()> {
        let mut f = Fixture::new()?;
        f.project("[project]\n")?;
        let api = f.root.join("local.script_api");
        fs::write(&api, API)?;
        f.ok()?;
        let n = "local.script_api.lua";
        fs::remove_file(f.dest.join(n))?;
        f.ok()?;
        assert!(f.generated(n)?.contains("function sample_api()"));
        fs::write(&api, API.replace("sample_api", "changed_api"))?;
        f.ok()?;
        assert!(f.generated(n)?.contains("function changed_api()"));
        fs::remove_file(api)?;
        f.ok()?;
        assert!(!f.dest.join(n).exists());
        Ok(())
    }
    #[test]
    fn do_not_claim_foreign_files_or_remove_replacements() -> Result<()> {
        let mut f = Fixture::new()?;
        fs::create_dir_all(f.dest.join("x"))?;
        fs::write(f.dest.join("x/foreign.lua"), "mine")?;
        f.archive(
            A,
            &[
                ("game.project", "[library]\ninclude_dirs=x"),
                ("x/foreign.lua", "generated"),
                ("x/owned.lua", "generated"),
            ],
        )?;
        assert!(!f.refresh()?.is_empty());
        fs::write(f.dest.join("x/owned.lua"), "modified")?;
        assert!(!f.refresh()?.is_empty());
        assert_eq!(f.generated("x/owned.lua")?, "modified");
        f.project("")?;
        f.ok()?;
        assert_eq!(f.generated("x/foreign.lua")?, "mine");
        assert_eq!(f.generated("x/owned.lua")?, "modified");
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn output_symlink_never_writes_or_deletes_outside() -> Result<()> {
        let mut f = Fixture::new()?;
        f.archive(
            A,
            &[
                ("game.project", "[library]\ninclude_dirs=x"),
                ("x/k.lua", "new"),
            ],
        )?;
        f.ok()?;
        let outside = f.root.parent().unwrap().join("outside");
        fs::rename(f.dest.join("x"), &outside)?;
        fs::write(outside.join("k.lua"), "old")?;
        std::os::unix::fs::symlink(&outside, f.dest.join("x"))?;
        assert!(!f.refresh()?.is_empty());
        assert_eq!(fs::read_to_string(outside.join("k.lua"))?, "old");
        assert!(f.index.refresh(&f.root, &f.root).is_err());
        Ok(())
    }
}
