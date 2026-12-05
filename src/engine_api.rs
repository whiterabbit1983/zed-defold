//! Install official Defold LuaLS annotations in the extension work directory.
use anyhow::{anyhow, bail, ensure, Context, Result};
use std::{
    collections::HashSet,
    fs,
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
};
use zed_extension_api::{self as zed, http_client as http, serde_json};

const CACHE: &str = "engine-api-v1";
const STABLE: &str = "https://d.defold.com/stable/info.json";
const ARCHIVE_LIMIT: usize = 32 << 20;
const LUA_LIMIT: u64 = 32 << 20;
const ENTRY_LIMIT: u64 = 4 << 20;
const INFO_LIMIT: usize = 8192;

type Fetch<'a> = dyn Fn(&str, usize) -> Result<Vec<u8>> + 'a;

fn get(url: &str, limit: usize) -> Result<Vec<u8>> {
    let stream = http::HttpRequest::builder()
        .method(http::HttpMethod::Get)
        .url(url)
        .redirect_policy(http::RedirectPolicy::FollowLimit(5))
        .build()
        .and_then(|r| r.fetch_stream())
        .map_err(|e| anyhow!(e))?;
    let mut data = Vec::new();
    while let Some(chunk) = stream.next_chunk().map_err(|e| anyhow!(e))? {
        ensure!(
            chunk.len() <= limit - data.len(),
            "Defold download exceeds size limit"
        );
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

fn sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|c| c.is_ascii_hexdigit())
}

fn release(s: &str) -> bool {
    if s.len() > 80 {
        return false;
    }
    let mut parts = s.split('-');
    let mut nums = parts.next().unwrap_or_default().split('.');
    (0..3).all(|_| {
        nums.next()
            .is_some_and(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
    }) && nums.next().is_none()
        && parts.all(|part| {
            part.split('.')
                .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_alphanumeric()))
        })
}

fn lua_name(path: &str) -> Option<&str> {
    let name = path.strip_prefix("doc/")?;
    let stem = name.strip_suffix(".lua")?;
    if stem.is_empty()
        || stem.starts_with('.')
        || name.len() > 180
        || !stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return None;
    }
    let device = stem.split('.').next()?.to_ascii_uppercase();
    if matches!(device.as_str(), "AUX" | "CON" | "NUL" | "PRN")
        || (device.len() == 4
            && (device.starts_with("COM") || device.starts_with("LPT"))
            && device.as_bytes()[3].is_ascii_digit())
    {
        return None;
    }
    Some(name)
}

// Only ordinary, single-disk ZIPs are needed. Bound the directory before
// ZipArchive can allocate from the entry counts in an untrusted footer.
fn check_footer(data: &[u8]) -> Result<()> {
    ensure!(
        (22..=ARCHIVE_LIMIT).contains(&data.len()),
        "Invalid Defold ZIP size"
    );
    let (body, end) = data.split_at(data.len() - 22);
    ensure!(
        end[..8] == *b"PK\x05\x06\0\0\0\0" && end[20..] == [0, 0],
        "Unsupported Defold ZIP footer"
    );
    ensure!(
        !body.windows(4).any(|s| s == b"PK\x05\x06")
            && !(body.len() >= 20 && body[body.len() - 20..].starts_with(b"PK\x06\x07")),
        "Ambiguous or ZIP64 Defold archive"
    );
    let n = u16::from_le_bytes([end[8], end[9]]);
    let size = u32::from_le_bytes(end[12..16].try_into()?) as usize;
    let start = u32::from_le_bytes(end[16..20].try_into()?) as usize;
    ensure!(
        n <= 4096
            && end[8..10] == end[10..12]
            && size <= 1 << 20
            && start.checked_add(size) == Some(body.len()),
        "Invalid or oversized Defold ZIP directory"
    );
    Ok(())
}

fn unpack(data: Vec<u8>, stage: &Path) -> Result<()> {
    check_footer(&data)?;
    let mut zip = zip::ZipArchive::new(Cursor::new(data))?;
    let mut names = HashSet::new();
    let mut remaining = LUA_LIMIT;
    let mut compressed_budget = ARCHIVE_LIMIT as u64;
    for i in 0..zip.len() {
        let raw = zip.by_index_raw(i)?;
        let Some(name) = lua_name(raw.name()) else {
            continue;
        };
        if !matches!(raw.unix_mode().unwrap_or_default() & 0o170000, 0 | 0o100000)
            || raw.size() == 0
        {
            continue;
        }
        let limit = ENTRY_LIMIT.min(remaining);
        ensure!(
            raw.size() <= limit && names.insert(name.to_ascii_lowercase()),
            "Oversized or duplicate Defold Lua entry"
        );
        compressed_budget = compressed_budget
            .checked_sub(raw.compressed_size())
            .context("Overlapping or oversized Defold ZIP data")?;
        let mut output = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(stage.join(name))?;
        drop(raw);
        let file = zip.by_index(i)?;
        let expected = file.size();
        let written = io::copy(&mut file.take(expected + 1), &mut output)?;
        ensure!(written == expected, "Invalid Defold Lua entry size");
        remaining -= written;
    }
    ensure!(!names.is_empty(), "This Defold archive has no official doc/*.lua annotations. Legacy JSON-only versions are not supported; no other version was substituted.");
    Ok(())
}

struct Stage(PathBuf);
impl Stage {
    fn new(cache: &Path) -> Result<Self> {
        for i in 0..1024 {
            let path = cache.join(format!(".stage-{i}"));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        bail!("Too many temporary Defold downloads")
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn cached(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
        && path
            .join(".complete")
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
        && path.read_dir().is_ok_and(|mut dir| {
            dir.any(|entry| {
                entry.is_ok_and(|e| {
                    e.path().extension().is_some_and(|ext| ext == "lua")
                        && e.file_type().is_ok_and(|t| t.is_file())
                })
            })
        })
}
fn install(cache: &Path, version: &str, fetch: &Fetch) -> Result<PathBuf> {
    let (key, url) = if sha(version) {
        let key = version.to_ascii_lowercase();
        let url = format!("https://d.defold.com/archive/{key}/engine/share/ref-doc.zip");
        (key, url)
    } else {
        ensure!(
            release(version),
            "Expected a Defold release number or full engine SHA"
        );
        (
            version.to_owned(),
            format!("https://github.com/defold/defold/releases/download/{version}/ref-doc.zip"),
        )
    };
    let dest = cache.join(key);
    if !cached(&dest) {
        let stage = Stage::new(cache)?;
        let library = stage.0.join("library");
        fs::create_dir(&library)?;
        unpack(fetch(&url, ARCHIVE_LIMIT)?, &library)?;
        fs::write(library.join(".complete"), b"")?;
        if let Err(e) = fs::rename(library, &dest) {
            if !cached(&dest) {
                return Err(e.into());
            }
        }
    }
    Ok(dest)
}
fn resolve(cache: &Path, version: Option<&str>, fetch: &Fetch) -> Result<PathBuf> {
    match fs::create_dir(cache) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => ensure!(
            cache.symlink_metadata()?.is_dir(),
            "Invalid Defold cache directory"
        ),
        r => r?,
    }
    if let Some(v) = version.filter(|s| !matches!(*s, "stable" | "auto")) {
        return install(cache, v, fetch)
            .with_context(|| format!("Cannot load requested Defold API {v}"));
    }
    let marker = cache.join("stable-version");
    let online = (|| -> Result<PathBuf> {
        let info: serde_json::Value = serde_json::from_slice(&fetch(STABLE, INFO_LIMIT)?)?;
        let mut errors = Vec::new();
        for key in ["sha1", "version"] {
            let Some(v) =
                info[key]
                    .as_str()
                    .filter(|v| if key == "sha1" { sha(v) } else { release(v) })
            else {
                continue;
            };
            match install(cache, v, fetch) {
                Ok(dest) => {
                    let tmp = Stage::new(cache)?;
                    let new = tmp.0.join("marker");
                    fs::write(
                        &new,
                        dest.file_name()
                            .and_then(|k| k.to_str())
                            .context("Invalid cache key")?,
                    )?;
                    fs::rename(new, &marker)?;
                    return Ok(dest);
                }
                Err(e) => errors.push(format!("{v}: {e:#}")),
            }
        }
        bail!(
            "Invalid or unavailable stable Defold API: {}",
            errors.join("; ")
        )
    })();
    online.or_else(|error| {
        if marker
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 80)
        {
            let mut key = String::new();
            fs::File::open(&marker)?.take(81).read_to_string(&mut key)?;
            if (sha(&key) || release(&key)) && cached(&cache.join(&key)) {
                eprintln!("zed-defold: using cached stable Defold API {key}: {error:#}");
                return Ok(cache.join(key));
            }
        }
        Err(error)
    })
}

pub fn library(id: &zed::LanguageServerId, version: Option<&str>) -> zed::Result<String> {
    let path = resolve(Path::new(CACHE), version, &|url, limit| {
        if url == STABLE {
            return get(url, limit);
        }
        zed::set_language_server_installation_status(
            id,
            &zed::LanguageServerInstallationStatus::Downloading,
        );
        let result = get(url, limit);
        zed::set_language_server_installation_status(
            id,
            &zed::LanguageServerInstallationStatus::None,
        );
        result
    })
    .map_err(|e| format!("{e:#}"))?;
    super::host_path(path.to_str().ok_or("Invalid engine cache path")?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    const SHA: &str = "abcdabcdabcdabcdabcdabcdabcdabcdabcdabcd";
    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.add_symlink("doc/link.lua", "../outside", SimpleFileOptions::default())
            .unwrap();
        zip.finish().unwrap().into_inner()
    }
    fn valid() -> Vec<u8> {
        archive(&[("doc/msg.lua", b"---@meta\nmsg = {}\n")])
    }
    fn no_net(_: &str, _: usize) -> Result<Vec<u8>> {
        panic!("unexpected network request")
    }
    #[test]
    fn exact_release_and_atomic_failure() {
        let temp = Stage::new(&std::env::temp_dir()).unwrap();
        let root = temp.0.join("cache");
        let version = Some("1.10.1");
        let err = resolve(&root, version, &|_, _| {
            Ok(archive(&[("doc/msg_doc.json", b"{}")]))
        })
        .unwrap_err();
        assert!(format!("{err:#}").contains("Legacy JSON-only"));
        assert_eq!(root.read_dir().unwrap().count(), 0);
        let dest = resolve(&root, version, &|url, limit| {
            assert_eq!(
                url,
                "https://github.com/defold/defold/releases/download/1.10.1/ref-doc.zip"
            );
            assert_eq!(limit, ARCHIVE_LIMIT);
            Ok(valid())
        })
        .unwrap();
        assert_eq!(dest, resolve(&root, version, &no_net).unwrap());
        for bad in [
            "1.2.3/../../x",
            "../stable",
            "1.0",
            "C:\\work",
            "",
            "1.2.3-.",
        ] {
            assert!(resolve(&root, Some(bad), &no_net).is_err());
        }
    }
    #[test]
    fn stable_offline_and_pin_isolation() {
        let temp = Stage::new(&std::env::temp_dir()).unwrap();
        let root = temp.0.join("cache");
        let dest = resolve(&root, None, &|url, limit| {
            if url == STABLE {
                assert_eq!(limit, INFO_LIMIT);
                Ok(
                    serde_json::json!({"sha1": SHA.to_uppercase(), "version":"1.14.1"})
                        .to_string()
                        .into_bytes(),
                )
            } else {
                assert_eq!(
                    url,
                    format!("https://d.defold.com/archive/{SHA}/engine/share/ref-doc.zip")
                );
                Ok(valid())
            }
        })
        .unwrap();
        let offline = |_: &str, _| bail!("offline");
        assert_eq!(dest, root.join(SHA));
        assert_eq!(dest, resolve(&root, Some("stable"), &offline).unwrap());
        assert!(resolve(&root, Some("1.1.1"), &offline).is_err());
        fs::write(root.join("stable-version"), "../outside").unwrap();
        assert!(resolve(&root, None, &offline).is_err());
    }
    #[test]
    fn filters_paths_and_bounds_output() {
        let tmp = Stage::new(&std::env::temp_dir()).unwrap();
        let data = archive(&[
            ("doc/msg.lua", b"ok"),
            ("doc/../escape.lua", b"x"),
            ("doc/a/b.lua", b"x"),
            ("doc/CoN.foo.lua", b"x"),
            ("doc/C:\\x.lua", b"x"),
            ("doc/.a.lua", b"x"),
            ("other.lua", b"x"),
        ]);
        unpack(data, &tmp.0).unwrap();
        assert_eq!(tmp.0.read_dir().unwrap().count(), 1);
        assert_eq!(fs::read(tmp.0.join("msg.lua")).unwrap(), b"ok");
        let big = archive(&[("doc/big.lua", &vec![0; ENTRY_LIMIT as usize + 1])]);
        assert!(unpack(big, &tmp.0).is_err());
        let mut bad = valid();
        let n = bad.len();
        bad[n - 14..n - 10].fill(0xff);
        assert!(check_footer(&bad).is_err());
    }
    // Optional smoke test against an unmodified official archive, without network access.
    #[test]
    #[ignore = "set DEFOLD_TEST_REF_DOC to a downloaded official ref-doc.zip"]
    fn official_archive() {
        let tmp = Stage::new(&std::env::temp_dir()).unwrap();
        let file = std::env::var("DEFOLD_TEST_REF_DOC").unwrap();
        unpack(fs::read(file).unwrap(), &tmp.0).unwrap();
        assert!(tmp.0.join("msg.lua").is_file());
    }
}
