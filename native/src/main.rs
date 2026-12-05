mod configuration;
mod engine;
mod libraries;
mod projects;
mod script_api;

use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, ExitCode},
    sync::mpsc,
    time::{Duration, Instant},
};

// Keep stdin/stdout attached directly to LuaLS: logs must only go to stderr.
struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[derive(serde::Deserialize)]
struct Launch {
    binary: PathBuf,
    worktree: PathBuf,
    cache: PathBuf,
    settings: Value,
}

fn run() -> Result<ExitCode> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let launch = env::var_os("DEFOLD_ZED_LAUNCH");
    if launch.is_none() && args.len() == 1 && args[0] == "--version" {
        println!("defold-zed-helper {}", env!("CARGO_PKG_VERSION"));
        return Ok(ExitCode::SUCCESS);
    }
    let (launch, server_args) = if let Some(context) = launch {
        (
            serde_json::from_str::<Launch>(
                context.to_str().context("invalid Zed launch context")?,
            )?,
            args,
        )
    } else if let [binary, worktree, cache, opts] = args.as_slice() {
        (
            Launch {
                binary: binary.into(),
                worktree: worktree.into(),
                cache: cache.into(),
                settings: serde_json::from_str(opts.to_str().context("settings are not UTF-8")?)?,
            },
            vec![],
        )
    } else {
        bail!("usage: defold-zed-helper <lua-language-server> <worktree> <cache> <settings-json>");
    };
    let binary = launch.binary.as_os_str();
    let worktree = launch.worktree.as_path();
    let cache = launch.cache.as_path();
    let settings = launch.settings;
    let project = match projects::discover(worktree) {
        Ok(project) => project,
        Err(err) => {
            eprintln!("zed-defold: {err:#}; starting plain LuaLS");
            None
        }
    };
    let Some(ref root) = project else {
        return serve(binary, &server_args, worktree, None, || ());
    };
    fs::create_dir_all(cache)?;
    // LuaLS matches native file events against these paths. Resolve macOS's
    // /var symlink, without adding verbatim path prefixes on Windows.
    let canonical_cache = dunce::canonicalize(cache)?;
    let cache = canonical_cache.as_path();
    let session = tempfile::Builder::new()
        .prefix("workspace-")
        .tempdir_in(cache)?;
    let lib = session.path().join("library");
    fs::create_dir(&lib)?;
    let mut paths = vec![lib.clone()];
    match engine::resolve(root, cache, &settings) {
        Ok(engine) => paths.push(dunce::simplified(&engine).to_path_buf()),
        Err(err) => eprintln!("zed-defold: engine completions unavailable: {err:#}"),
    }
    let config = session.path().join("luals.json");
    let mut last_config = None;
    let mut index = libraries::Index::for_worktree(worktree)?;
    let mut previous = Vec::new();
    let mut refresh = || {
        let mut issues = index
            .refresh(root, &lib)
            .unwrap_or_else(|e| vec![format!("Cannot update dependency index: {e:#}")]);
        let rc = configuration::read_rc(worktree).unwrap_or_else(|e| {
            issues.push(format!("Cannot read LuaLS project settings: {e:#}"));
            Value::Null
        });
        let cfg = configuration::generate(&paths, &settings["luaSettings"], &rc);
        if last_config.as_ref() != Some(&cfg) {
            let write = || -> Result<()> {
                let mut tmp = tempfile::NamedTempFile::new_in(session.path())?;
                tmp.write_all(&serde_json::to_vec(&cfg)?)?;
                tmp.persist(&config)?;
                Ok(())
            };
            match write() {
                Ok(()) => last_config = Some(cfg),
                Err(e) => issues.push(format!("Cannot update LuaLS configuration: {e:#}")),
            }
        }
        if issues != previous {
            for issue in &issues {
                eprintln!("zed-defold: {issue}");
            }
            previous = issues;
        }
    };
    refresh();
    serve(binary, &server_args, worktree, Some(&config), refresh)
}

fn serve(
    binary: &OsStr,
    server_args: &[OsString],
    worktree: &Path,
    config: Option<&Path>,
    mut refresh: impl FnMut(),
) -> Result<ExitCode> {
    let (tx, rx) = mpsc::sync_channel(1);
    ctrlc::set_handler(move || {
        let _ = tx.try_send(());
    })?;
    let mut cmd = Command::new(binary);
    if let Some(config) = config {
        cmd.arg(format!("--configpath={}", config.display()));
    }
    cmd.args(server_args).env_remove("DEFOLD_ZED_LAUNCH");
    let mut server = Server(cmd.current_dir(worktree).spawn().context("start LuaLS")?);
    let mut last_refresh = Instant::now();
    loop {
        if let Some(status) = server.0.try_wait()? {
            return Ok(if status.success() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            });
        }
        if rx.recv_timeout(Duration::from_millis(250)).is_ok() {
            return Ok(ExitCode::SUCCESS);
        }
        if last_refresh.elapsed() >= Duration::from_secs(4) {
            refresh();
            last_refresh = Instant::now();
        }
    }
}

fn main() -> ExitCode {
    run().unwrap_or_else(|err| {
        eprintln!("zed-defold: {err:#}");
        ExitCode::FAILURE
    })
}
