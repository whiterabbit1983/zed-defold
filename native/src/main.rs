mod engine;
mod libraries;
mod script_api;

use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::mpsc,
    time::Duration,
};

const USAGE: &str = "Usage: defold-zed-helper prepare [--watch] [--editor-path PATH | --version VERSION] [--project PATH]";

// Check each generated directory, not just its final component.
fn directory(path: &Path) -> Result<()> {
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            ensure!(
                path.symlink_metadata()?.is_dir(),
                "refusing non-directory: {}",
                path.display()
            );
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

fn prepared(dir: &Path, engine: bool) -> Result<()> {
    let path = dir.join("prepared.json");
    let data = json!({"schema":1,"engine":engine});
    let replace = match path.symlink_metadata() {
        Ok(m) => {
            ensure!(
                m.is_file() && m.len() <= 1024,
                "refusing unowned prepared.json"
            );
            let old: Value = serde_json::from_slice(&fs::read(&path)?)?;
            if old == data {
                return Ok(());
            }
            ensure!(
                old == json!({"schema":1,"engine":!engine}),
                "refusing unowned prepared.json"
            );
            true
        }
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    writeln!(tmp, "{data}")?;
    if replace {
        tmp.persist(&path)?;
    } else {
        tmp.persist_noclobber(&path)?;
    }
    Ok(())
}

// LuaLS can give a project library list precedence over the LSP settings.
// This diagnostic is advisory: never change the user's LuaLS configuration.
fn warn_luarc(root: &Path) {
    fn contains_library(v: &Value, key: &str) -> bool {
        v.get(key).is_some()
            || key.match_indices('.').any(|(i, _)| {
                v.get(&key[..i])
                    .is_some_and(|v| contains_library(v, &key[i + 1..]))
            })
    }
    for name in [".luarc.json", ".luarc.jsonc"] {
        let path = root.join(name);
        if !path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 1024 * 1024)
        {
            continue;
        }
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let Ok(rc) = jsonc_parser::parse_to_serde_value(
            text.trim_start_matches('\u{feff}'),
            &Default::default(),
        ) else {
            continue;
        };
        if contains_library(&rc, "workspace.library")
            || contains_library(&rc, "Lua.workspace.library")
        {
            eprintln!("warning: {name} sets workspace.library and can override the prepared libraries. Remove that key and move its paths to lsp.lua-language-server.settings.Lua.workspace.library in Zed.");
        }
        break;
    }
}

fn run() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let first = args.next();
    if first
        .as_deref()
        .is_some_and(|s| s == "--version" || s == "-V")
    {
        println!("defold-zed-helper {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if first.as_deref().is_some_and(|s| s == "--help" || s == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    ensure!(first.as_deref().is_some_and(|s| s == "prepare"), "{USAGE}");
    let (mut project, mut settings, mut watch) = (None, None, false);
    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("--help" | "-h") => {
                println!("{USAGE}");
                return Ok(());
            }
            Some("--watch") if !watch => watch = true,
            Some("--project" | "--version" | "--editor-path") => {
                let value = args
                    .next()
                    .filter(|v| !v.is_empty() && !v.to_string_lossy().starts_with("--"))
                    .context("option requires a value")?;
                if flag == "--project" {
                    ensure!(project.is_none(), "duplicate --project");
                    project = Some(PathBuf::from(value));
                } else {
                    ensure!(settings.is_none(), "specify one engine option only");
                    let key = if flag == "--version" {
                        "version"
                    } else {
                        "editorPath"
                    };
                    settings =
                        Some(json!({(key):value.to_str().context("engine option must be UTF-8")?}));
                }
            }
            _ => bail!("unexpected option: {}\n{USAGE}", flag.to_string_lossy()),
        }
    }
    let path = project.unwrap_or(env::current_dir()?);
    let root = if path.is_file() && path.file_name().is_some_and(|n| n == "game.project") {
        path.parent().unwrap().join(".")
    } else {
        path
    };
    ensure!(
        root.join("game.project").is_file(),
        "no game.project in {}",
        root.display()
    );
    let root = dunce::canonicalize(root)?;
    warn_luarc(&root);
    let dir = root.join(".defold-zed");
    let lib = dir.join("library");
    let mut index = libraries::Index::default();
    let mut refresh = || -> Result<Vec<String>> {
        directory(&dir)?;
        directory(&lib)?;
        index.refresh(&root, &lib)
    };
    let mut warnings = refresh()?;
    for issue in &warnings {
        eprintln!("warning: {issue}");
    }
    let dest = dir.join("engine");
    if let Some(ref settings) = settings {
        let cache = dir.join("cache");
        directory(&cache)?;
        directory(&cache.join("engine"))?;
        let source = engine::resolve(&root, &cache, settings)?;
        directory(&dest)?;
        let issues = libraries::publish_engine(Some(&source), &dest)?;
        ensure!(
            issues.is_empty(),
            "cannot publish engine: {}",
            issues.join("; ")
        );
    } else if dest.exists() {
        directory(&dest)?;
        for issue in libraries::publish_engine(None, &dest)? {
            eprintln!("warning: {issue}");
        }
    }
    prepared(&dir, settings.is_some())?;
    if watch {
        let (tx, rx) = mpsc::sync_channel(1);
        ctrlc::set_handler(move || {
            let _ = tx.try_send(());
        })?;
        while rx.recv_timeout(Duration::from_secs(4)).is_err() {
            let next = refresh().unwrap_or_else(|e| vec![format!("Cannot update library: {e:#}")]);
            if next != warnings {
                for issue in &next {
                    eprintln!("warning: {issue}");
                }
                warnings = next;
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("defold-zed-helper: {e:#}");
            ExitCode::FAILURE
        }
    }
}
