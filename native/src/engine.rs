//! Resolve the official Defold ref-doc archive to a local LuaLS library.
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const LIMIT: usize = 64 << 20;
const STABLE: &str = "https://d.defold.com/stable/info.json";
fn bounded(input: impl Read, max: usize) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    input.take(max as u64 + 1).read_to_end(&mut buf)?;
    ensure!(buf.len() <= max, "Defold data exceeds size limit");
    Ok(buf)
}
fn get(url: &str, max: usize) -> Result<Vec<u8>> {
    let response = ureq::AgentBuilder::new()
        .https_only(true)
        .timeout(Duration::from_secs(15))
        .build()
        .get(url)
        .call()?;
    bounded(response.into_reader(), max)
}
fn sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|c| c.is_ascii_hexdigit())
}
fn tag(s: &str) -> bool {
    let mut rest = s;
    for i in 0..3 {
        if i != 0 {
            let Some(r) = rest.strip_prefix('.') else {
                return false;
            };
            rest = r;
        }
        let n = rest.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 {
            return false;
        }
        rest = &rest[n..];
    }
    while !rest.is_empty() {
        if !rest.starts_with(['-', '.']) {
            return false;
        }
        rest = &rest[1..];
        let n = rest.bytes().take_while(u8::is_ascii_alphanumeric).count();
        if n == 0 {
            return false;
        }
        rest = &rest[n..];
    }
    true
}
fn versions(hash: &str, release: &str) -> Vec<String> {
    let mut v = vec![];
    if sha(hash) {
        v.push(hash.to_ascii_lowercase())
    }
    if tag(release) {
        v.push(release.to_owned())
    }
    v
}
fn records(dir: &Path) -> Vec<PathBuf> {
    let Some(data) = fs::File::open(dir.join("installations.json"))
        .ok()
        .and_then(|f| bounded(f, 128 << 10).ok())
    else {
        return vec![];
    };
    let Ok(mut entries) = serde_json::from_slice::<Vec<Value>>(&data) else {
        return vec![];
    };
    entries.sort_by(|a, b| {
        b["lastLaunchedAt"]
            .as_str()
            .cmp(&a["lastLaunchedAt"].as_str())
    });
    entries
        .iter()
        .flat_map(|e| {
            ["installPath", "launcherPath"]
                .into_iter()
                .filter_map(move |k| e[k].as_str().map(PathBuf::from))
        })
        .filter(|p| p.is_absolute())
        .collect()
}
fn envpath(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}
fn installs() -> Vec<PathBuf> {
    let mut paths: Vec<_> = ["DEFOLD_EDITOR_PATH", "DEFOLD_HOME"]
        .into_iter()
        .filter_map(envpath)
        .collect();
    let home = dirs::home_dir();
    let mut support = vec![];
    let mut defaults = vec![];
    if cfg!(target_os = "macos") {
        if let Some(h) = home {
            support.push(h.join("Library/Application Support/Defold"));
            defaults.push(h.join("Applications/Defold.app"))
        }
        defaults.push("/Applications/Defold.app".into());
    } else if cfg!(windows) {
        support.extend(
            ["LOCALAPPDATA", "APPDATA"]
                .into_iter()
                .filter_map(envpath)
                .map(|p| p.join("Defold")),
        );
        for p in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(envpath)
        {
            defaults.extend([p.join("Defold"), p.join("Programs/Defold")])
        }
    } else {
        defaults.extend([PathBuf::from("/opt/Defold"), "/opt/defold".into()]);
        if let Some(h) = home {
            support.extend([
                h.join(".Defold"),
                envpath("XDG_DATA_HOME")
                    .unwrap_or_else(|| h.join(".local/share"))
                    .join("Defold"),
            ]);
            defaults.extend([h.join("Defold"), h.join(".local/share/Defold")]);
        }
    }
    for dir in support {
        paths.extend(records(&dir))
    }
    if let Some(path) = env::var_os("PATH") {
        for name in ["Defold", "defold"] {
            for dir in env::split_paths(&path) {
                let p = dir.join(format!("{name}{}", env::consts::EXE_SUFFIX));
                let Ok(meta) = p.metadata() else { continue };
                if !meta.is_file() {
                    continue;
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if meta.permissions().mode() & 0o111 == 0 {
                        continue;
                    }
                }
                paths.push(p);
                break;
            }
        }
    }
    paths.extend(defaults);
    paths
}
fn installed(path: &Path) -> Vec<String> {
    let Ok(path) = path.canonicalize() else {
        return vec![];
    };
    let base = if path.is_file() {
        path.parent().unwrap_or(&path)
    } else {
        &path
    };
    for p in [
        base.join("config"),
        base.join("Contents/Resources/config"),
        base.join("../Resources/config"),
    ] {
        let Some(config) = fs::File::open(p)
            .ok()
            .and_then(|f| bounded(f, 1 << 20).ok())
            .and_then(|b| String::from_utf8(b).ok())
        else {
            continue;
        };
        let (mut build, mut hash, mut release) = (false, "", "");
        for l in config.lines().map(str::trim) {
            if l.starts_with('[') {
                build = l == "[build]"
            } else if build {
                if let Some((k, v)) = l.split_once(['=', ':']) {
                    match k.trim().to_ascii_lowercase().as_str() {
                        "engine_sha1" => hash = v.trim(),
                        "version" => release = v.trim(),
                        _ => {}
                    }
                }
            }
        }
        let v = versions(hash, release);
        if !v.is_empty() {
            return v;
        }
    }
    vec![]
}
fn ident(s: &str) -> bool {
    s.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic())
        && s.bytes().all(|c| c == b'_' || c.is_ascii_alphanumeric())
        && !matches!(
            s,
            "and"
                | "break"
                | "do"
                | "else"
                | "elseif"
                | "end"
                | "false"
                | "for"
                | "function"
                | "if"
                | "in"
                | "local"
                | "nil"
                | "not"
                | "or"
                | "repeat"
                | "return"
                | "then"
                | "true"
                | "until"
                | "while"
        )
}
fn legacy(doc: &Value, max: usize) -> Result<Vec<u8>> {
    let mut out = String::from("---@meta\n");
    let mut seen = HashSet::new();
    let mut tables = HashSet::new();
    let info = &doc["info"];
    if info["group"] == "DEFOLD SDK"
        || info["language"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && !s.eq_ignore_ascii_case("lua"))
    {
        return Ok(vec![]);
    }
    for item in doc["elements"].as_array().into_iter().flatten() {
        let name = item["name"].as_str().unwrap_or_default();
        let kind = item["type"].as_str().unwrap_or_default();
        if !matches!(kind, "FUNCTION" | "VARIABLE" | "CONSTANT")
            || !name.split('.').all(ident)
            || !seen.insert(name)
        {
            continue;
        }
        for (i, _) in name.match_indices('.') {
            let t = &name[..i];
            if tables.insert(t) {
                out.push_str(t);
                out.push_str(" = {}\n");
                ensure!(out.len() <= max, "Lua documentation exceeds limit")
            }
        }
        if let Some(brief) = item["brief"].as_str() {
            let mut words = brief.split_whitespace();
            if let Some(first) = words.next() {
                out.push_str("---");
                out.push_str(first);
                for w in words {
                    out.push(' ');
                    out.push_str(w)
                }
                out.push('\n')
            }
        }
        if kind == "FUNCTION" {
            let mut params = HashSet::new();
            out.push_str("function ");
            out.push_str(name);
            out.push('(');
            for (i, p) in item["parameters"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                if i > 0 {
                    out.push_str(", ")
                }
                let arg = p["name"]
                    .as_str()
                    .unwrap_or_default()
                    .trim_matches(['[', ']']);
                if arg == "..." {
                    out.push_str(arg);
                    break;
                }
                let mut a = arg.to_owned();
                if !ident(arg) || params.contains(arg) {
                    a = format!("arg{}", i + 1);
                    while params.contains(&a) {
                        a.push('_')
                    }
                }
                out.push_str(&a);
                params.insert(a);
            }
            out.push_str(") end\n");
        } else {
            out.push_str(name);
            out.push_str(" = nil\n")
        }
        ensure!(out.len() <= max, "Lua documentation exceeds limit");
    }
    Ok(if seen.is_empty() {
        vec![]
    } else {
        out.into_bytes()
    })
}
fn doc_name(path: &str) -> Option<&str> {
    let n = path.strip_prefix("doc/")?;
    let stem = n
        .strip_suffix(".lua")
        .or_else(|| n.strip_suffix("_doc.json"))?;
    if stem.is_empty()
        || n.starts_with('.')
        || !n
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
    {
        return None;
    }
    // Legacy files change suffix before creation. Check the final device name.
    let device = stem.split('.').next()?.to_ascii_uppercase();
    if matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (device.len() == 4
            && device.as_bytes()[3].is_ascii_digit()
            && (device.starts_with("COM") || device.starts_with("LPT")))
    {
        return None;
    }
    Some(n)
}
fn unpack(data: Vec<u8>, stage: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(data))?;
    let mut files = vec![];
    let mut modern = false;
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i)?;
        if !matches!(entry.unix_mode().unwrap_or(0) & 0o170000, 0 | 0o100000) {
            continue;
        }
        if let Some(n) = doc_name(entry.name()) {
            modern |= n.ends_with(".lua");
            files.push((i, n.to_owned()))
        }
    }
    let (mut remaining, mut out_limit, mut count) = (LIMIT, LIMIT, 0);
    for (i, n) in files {
        if modern != n.ends_with(".lua") {
            continue;
        }
        let entry = archive.by_index(i)?;
        ensure!(
            entry.size() <= remaining as u64,
            "Defold documentation exceeds size limit"
        );
        let buf = bounded(entry, remaining)?;
        remaining -= buf.len();
        let (n, buf) = if modern {
            (n, buf)
        } else {
            (
                format!("{}.lua", n.strip_suffix("_doc.json").unwrap()),
                legacy(&serde_json::from_slice(&buf)?, out_limit)?,
            )
        };
        if !buf.is_empty() {
            out_limit -= buf.len();
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(stage.join(n))?
                .write_all(&buf)?;
            count += 1
        }
    }
    ensure!(count > 0, "No Lua API in official Defold ref-doc.zip");
    Ok(())
}
fn regular(p: &Path) -> bool {
    p.symlink_metadata().is_ok_and(|m| m.is_file())
}
fn cached(p: &Path) -> bool {
    p.symlink_metadata().is_ok_and(|m| m.is_dir())
        && regular(&p.join(".complete"))
        && p.read_dir().is_ok_and(|mut it| {
            it.any(|e| {
                e.is_ok_and(|e| {
                    e.path().extension().is_some_and(|x| x == "lua") && regular(&e.path())
                })
            })
        })
}
type Fetch<'a> = dyn Fn(&str, usize) -> Result<Vec<u8>> + 'a;
fn library(cache: &Path, versions: &[String], fetch: &Fetch) -> Result<PathBuf> {
    let mut errors = vec![];
    for v in versions {
        let dest = cache.join(v);
        if cached(&dest) {
            return Ok(dest);
        }
        let url = if sha(v) {
            format!("https://d.defold.com/archive/{v}/engine/share/ref-doc.zip")
        } else {
            format!("https://github.com/defold/defold/releases/download/{v}/ref-doc.zip")
        };
        let result = (|| -> Result<()> {
            let data = fetch(&url, LIMIT)?;
            let tmp = tempfile::tempdir_in(cache)?;
            let stage = tmp.path().join("library");
            fs::create_dir(&stage)?;
            unpack(data, &stage)?;
            fs::File::create(stage.join(".complete"))?;
            if let Err(e) = fs::rename(stage, &dest) {
                if !cached(&dest) {
                    return Err(e.into());
                }
            }
            Ok(())
        })();
        match result {
            Ok(()) => return Ok(dest),
            Err(e) => errors.push(format!("{v}: {e:#}")),
        }
    }
    bail!("Cannot load official Defold API: {}", errors.join("; "))
}
fn local(root: &Path, s: &str) -> PathBuf {
    let p = Path::new(s);
    if let Ok(r) = p.strip_prefix("~") {
        if let Some(h) = dirs::home_dir() {
            return h.join(r);
        }
    }
    root.join(p)
}
pub fn resolve(root: &Path, cache: &Path, settings: &Value) -> Result<PathBuf> {
    resolve_with(root, cache, settings, &get, installs)
}
fn resolve_with(
    root: &Path,
    cache: &Path,
    settings: &Value,
    fetch: &Fetch,
    discover: impl FnOnce() -> Vec<PathBuf>,
) -> Result<PathBuf> {
    let setting = |k: &str| -> Result<Option<&str>> {
        let v = &settings[k];
        if v.is_null() {
            Ok(None)
        } else {
            Ok(
                Some(v.as_str().ok_or_else(|| anyhow!("{k} must be a string"))?)
                    .filter(|s| !s.is_empty()),
            )
        }
    };
    if let Some(s) = setting("apiPath")? {
        let path = local(root, s);
        ensure!(
            path.is_dir()
                && walkdir::WalkDir::new(&path).into_iter().flatten().any(|e| e
                    .path()
                    .extension()
                    .is_some_and(|x| x == "lua")
                    && e.path().is_file()),
            "apiPath is not a Lua library directory: {}",
            path.display()
        );
        return Ok(path.canonicalize()?);
    }
    let cache = cache.join("engine");
    fs::create_dir_all(&cache)?;
    let cache = cache.canonicalize()?;
    let version = setting("version")?;
    if let Some(v) = version.filter(|s| !matches!(*s, "stable" | "auto")) {
        let vs = versions(v, v);
        ensure!(
            !vs.is_empty(),
            "Defold version must be a release number or a full engine SHA"
        );
        return library(&cache, &vs, fetch);
    }
    if version != Some("stable") {
        let editor = setting("editorPath")?;
        let paths = editor
            .map(|s| vec![local(root, s)])
            .unwrap_or_else(discover);
        let mut candidates = HashMap::new();
        for path in paths {
            let vs = installed(&path);
            if let Some(key) = vs.first() {
                candidates.insert(key.clone(), vs);
            }
        }
        ensure!(
            candidates.len() <= 1,
            "Multiple Defold engines found; set editorPath or version for this project"
        );
        if let Some(vs) = candidates.into_values().next() {
            return library(&cache, &vs, fetch);
        }
        ensure!(
            editor.is_none(),
            "Cannot read engine version at configured editorPath"
        );
        eprintln!("warning: Defold editor version not found; using stable API");
    }
    let marker = cache.join("stable-version");
    let stable = (|| -> Result<_> {
        let info: Value = serde_json::from_slice(&fetch(STABLE, 8192)?)?;
        let vs = versions(
            info["sha1"].as_str().unwrap_or_default(),
            info["version"].as_str().unwrap_or_default(),
        );
        ensure!(!vs.is_empty(), "Invalid stable Defold metadata");
        library(&cache, &vs, fetch)
    })();
    match stable {
        Ok(p) => {
            let mut tmp = tempfile::NamedTempFile::new_in(&cache)?;
            tmp.write_all(p.file_name().unwrap().to_str().unwrap().as_bytes())?;
            tmp.persist(marker)?;
            Ok(p)
        }
        Err(e) => {
            if regular(&marker) {
                if let Some(s) = fs::File::open(&marker)
                    .ok()
                    .and_then(|f| bounded(f, 8192).ok())
                    .and_then(|b| String::from_utf8(b).ok())
                {
                    let v = s.trim();
                    if (sha(v) || tag(v)) && cached(&cache.join(v)) {
                        eprintln!("warning: using cached stable Defold API {v}: {e:#}");
                        return Ok(cache.join(v));
                    }
                }
            }
            Err(e).context("Cannot resolve stable Defold API")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use zip::write::SimpleFileOptions;
    const SHA: &str = "abababababababababababababababababababab";
    const LUA: &str = "---@meta\nmsg = {}\nfunction msg.post(url) end\n";
    fn zip(entries: &[(&str, &str)], link: bool) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (n, s) in entries {
            zip.start_file(*n, SimpleFileOptions::default()).unwrap();
            zip.write_all(s.as_bytes()).unwrap()
        }
        if link {
            zip.add_symlink("doc/link.lua", "/tmp/outside", SimpleFileOptions::default())
                .unwrap()
        }
        zip.finish().unwrap().into_inner()
    }
    fn archive() -> Vec<u8> {
        zip(&[("doc/src-script_msg.cpp_doc.lua", LUA)], false)
    }
    struct Project(tempfile::TempDir);
    impl Project {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }
        fn root(&self) -> &Path {
            self.0.path()
        }
        fn run(&self, s: Value, f: &Fetch) -> Result<PathBuf> {
            resolve_with(self.root(), &self.root().join("cache"), &s, f, Vec::new)
        }
        fn file(&self, name: &str, data: &str) -> PathBuf {
            let p = self.root().join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, data).unwrap();
            p
        }
    }
    fn no_net(_: &str, _: usize) -> Result<Vec<u8>> {
        panic!("unexpected network request")
    }
    #[test]
    fn local_override() {
        let p = Project::new();
        p.file("library/deep/api.lua", LUA);
        assert_eq!(
            p.run(json!({"apiPath":"library","version":"invalid"}), &no_net)
                .unwrap(),
            p.root().join("library").canonicalize().unwrap()
        );
        assert!(p
            .run(json!({"apiPath":"missing"}), &no_net)
            .unwrap_err()
            .to_string()
            .contains("apiPath"))
    }
    #[test]
    fn tag_cache_and_transaction() {
        let p = Project::new();
        let setting = json!({"version":"1.13.1","editorPath":"unused"});
        let e = p.run(setting.clone(), &|_, _| Ok(vec![0])).unwrap_err();
        assert!(e.to_string().contains("1.13.1"));
        assert_eq!(p.root().join("cache/engine").read_dir().unwrap().count(), 0);
        let dest = p
            .run(setting.clone(), &|url, max| {
                assert_eq!(
                    url,
                    "https://github.com/defold/defold/releases/download/1.13.1/ref-doc.zip"
                );
                assert_eq!(max, LIMIT);
                Ok(archive())
            })
            .unwrap();
        assert_eq!(
            fs::read_to_string(dest.join("src-script_msg.cpp_doc.lua")).unwrap(),
            LUA
        );
        assert_eq!(p.run(setting, &no_net).unwrap(), dest);
    }
    #[test]
    fn editor_layouts() {
        let p = Project::new();
        for (i, (bin, config)) in [
            (
                "Defold.app/Contents/MacOS/Defold",
                "Defold.app/Contents/Resources/config",
            ),
            ("linux/Defold", "linux/config"),
            ("win/Defold.exe", "win/config"),
        ]
        .into_iter()
        .enumerate()
        {
            p.file(bin, "");
            p.file(
                config,
                &format!(
                    "[build]\neditor_sha1={}\nengine_sha1={}\nversion=1.13.1\n",
                    "ff".repeat(20),
                    SHA.to_uppercase()
                ),
            );
            let path = p
                .run(json!({"editorPath":bin}), &|url, _| {
                    assert_eq!(i, 0);
                    assert_eq!(
                        url,
                        format!("https://d.defold.com/archive/{SHA}/engine/share/ref-doc.zip")
                    );
                    Ok(archive())
                })
                .unwrap();
            assert!(path.ends_with(SHA));
        }
        assert!(p
            .run(json!({"editorPath":"Defold.app"}), &no_net)
            .unwrap()
            .ends_with(SHA));
    }
    #[test]
    fn recent_install_and_ambiguity() {
        let p = Project::new();
        let one = p.root().join("custom");
        let two = p.root().join("another");
        p.file("custom/config", "[build]\nversion=1.13.1");
        p.file("another/config", "[build]\nversion=1.14.1");
        p.file(
            "records/installations.json",
            &json!([{"installPath":"relative"},{"installPath":one,"lastLaunchedAt":"2025"}])
                .to_string(),
        );
        let paths = records(&p.root().join("records"));
        assert_eq!(paths.as_slice(), std::slice::from_ref(&one));
        let cache = p.root().join("cache");
        assert!(
            resolve_with(p.root(), &cache, &json!({}), &|_, _| Ok(archive()), || {
                paths
            })
            .unwrap()
            .ends_with("1.13.1")
        );
        assert!(
            resolve_with(p.root(), &cache, &json!({}), &no_net, || vec![one, two])
                .unwrap_err()
                .to_string()
                .contains("Multiple Defold")
        );
        assert!(p
            .run(json!({"editorPath":"missing"}), &no_net)
            .unwrap_err()
            .to_string()
            .contains("editorPath"));
    }
    #[test]
    fn release_fallback() {
        let p = Project::new();
        p.file(
            "config",
            &format!("[build]\nengine_sha1={SHA}\nversion=1.13.1"),
        );
        let mut_called = std::cell::Cell::new(false);
        let path = p
            .run(json!({"editorPath":"."}), &|url, _| {
                if url.contains(SHA) {
                    mut_called.set(true);
                    bail!("not found")
                }
                assert!(url.contains("releases/download/1.13.1/"));
                Ok(archive())
            })
            .unwrap();
        assert!(mut_called.get());
        assert!(path.ends_with("1.13.1"));
    }
    #[test]
    fn stable_and_offline() {
        let p = Project::new();
        let path = p
            .run(json!({}), &|url, limit| {
                if url == STABLE {
                    assert_eq!(limit, 8192);
                    Ok(json!({"sha1":SHA,"version":"1.13.1"})
                        .to_string()
                        .into_bytes())
                } else {
                    Ok(archive())
                }
            })
            .unwrap();
        let offline = |_: &str, _| bail!("offline");
        assert_eq!(
            p.run(json!({"version":"stable","editorPath":"missing"}), &offline)
                .unwrap(),
            path
        );
        assert!(p
            .run(json!({"version":"1.2.3"}), &offline)
            .unwrap_err()
            .to_string()
            .contains("offline"));
        p.file("cache/engine/stable-version", "../elsewhere");
        assert!(p.run(json!({}), &offline).is_err());
    }
    #[test]
    fn legacy_annotations() {
        let p = Project::new();
        let mut doc = json!({"info":{"group":"SCRIPT"},"elements":[{"name":"msg.post","type":"FUNCTION","parameters":[{"name":"url"},{"name":"[message]"},{"name":"if"},{"name":"message"},{"name":"..."}]},{"name":"msg.CONSTANT","brief":"hello\nworld","type":"VARIABLE"},{"name":"msg.end","type":"CONSTANT"}]});
        let good = doc.to_string();
        doc["info"]["group"] = json!("DEFOLD SDK");
        let path = p
            .run(json!({"version":"1.10.1"}), &|_, _| {
                Ok(zip(
                    &[
                        ("doc/msg_doc.json", &good),
                        ("doc/dmGui_doc.json", &doc.to_string()),
                    ],
                    false,
                ))
            })
            .unwrap();
        assert_eq!(fs::read_to_string(path.join("msg.lua")).unwrap(),"---@meta\nmsg = {}\nfunction msg.post(url, message, arg3, arg4, ...) end\n---hello world\nmsg.CONSTANT = nil\n");
        assert!(!path.join("dmGui.lua").exists());
    }
    #[test]
    fn strict_archive_filter() {
        let p = Project::new();
        let path = p
            .run(json!({"version":SHA}), &|_, _| {
                Ok(zip(
                    &[
                        ("doc/msg.lua", LUA),
                        ("doc/../escape.lua", "x"),
                        ("doc/nested/file.lua", "x"),
                        ("/tmp/escape.lua", "x"),
                        ("doc/aux.lua", "x"),
                        ("doc/C:\\escape.lua", "x"),
                        ("doc/msg_doc.json", "ignored"),
                    ],
                    true,
                ))
            })
            .unwrap();
        assert_eq!(path.read_dir().unwrap().count(), 2);
        assert_eq!(fs::read_to_string(path.join("msg.lua")).unwrap(), LUA);
        assert!(p.run(json!({"version":"../../escape"}), &no_net).is_err());
        assert!(doc_name("doc/aux_doc.json").is_none());
        assert!(bounded(&b"1234"[..], 3).is_err());
    }
}
