use std::{fs, path::Path};
use zed_extension_api::{self as zed, settings::LspSettings, LanguageServerId, Result};

use zed::serde_json::{json, Value};

struct DefoldExtension;
const LUALS: &str = "3.19.2";

// WASI uses /C:/... for some Windows host paths.
fn host_path(relative: &str) -> Result<String> {
    let path = std::env::current_dir()
        .map_err(|e| e.to_string())?
        .join(relative);
    let p = path.to_string_lossy();
    Ok(
        if p.starts_with('/') && p.as_bytes().get(2) == Some(&b':') {
            p[1..].into()
        } else {
            p.into_owned()
        },
    )
}

// Prefer a locally built helper for dev installs. Published builds use a
// version-specific asset from this extension's own repository.
fn helper(id: &LanguageServerId, tree: &zed::Worktree) -> Result<String> {
    if let Some(binary) = tree.which("defold-zed-helper") {
        return Ok(binary);
    }
    let (os, arch) = zed::current_platform();
    let platform = match os {
        zed::Os::Mac => "darwin",
        zed::Os::Linux => "linux",
        zed::Os::Windows => "windows",
    };
    let cpu = match arch {
        zed::Architecture::Aarch64 => "arm64",
        zed::Architecture::X8664 => "x64",
        _ => return Err("Build defold-zed-helper for this architecture and add it to PATH".into()),
    };
    let exe = if platform == "windows" { ".exe" } else { "" };
    let version = env!("CARGO_PKG_VERSION");
    let asset = format!("defold-zed-helper-{platform}-{cpu}{exe}");
    let dir = format!("native-{version}");
    let path = format!("{dir}/{asset}");
    if !Path::new(&path).is_file() {
        fs::create_dir_all(&dir).map_err(|e| format!("create helper directory: {:?}", e.kind()))?;
        let tmp = format!("{path}.download");
        let url = format!(
            "https://github.com/whiterabbit1983/zed-defold/releases/download/v{version}/{asset}"
        );
        zed::set_language_server_installation_status(
            id,
            &zed::LanguageServerInstallationStatus::Downloading,
        );
        zed::download_file(&url, &tmp, zed::DownloadedFileType::Uncompressed)
            .map_err(|_| format!("download failed for {asset}; for a dev install, run cargo install --locked --path native and restart Zed"))?;
        if platform != "windows" {
            zed::make_file_executable(&tmp).map_err(|_| "cannot mark helper executable")?;
        }
        fs::rename(tmp, &path).map_err(|e| format!("install helper: {:?}", e.kind()))?;
    }
    host_path(&path)
}

fn luals(id: &LanguageServerId, tree: &zed::Worktree) -> Result<String> {
    if let Some(binary) = tree.which("lua-language-server") {
        return Ok(binary);
    }
    let (os, arch) = zed::current_platform();
    let (platform, suffix, exe, format) = match os {
        zed::Os::Mac => ("darwin", "tar.gz", "", zed::DownloadedFileType::GzipTar),
        zed::Os::Linux => ("linux", "tar.gz", "", zed::DownloadedFileType::GzipTar),
        zed::Os::Windows => ("win32", "zip", ".exe", zed::DownloadedFileType::Zip),
    };
    let cpu = match arch {
        zed::Architecture::Aarch64 if platform != "win32" => "arm64",
        zed::Architecture::X8664 => "x64",
        zed::Architecture::X86 if platform == "win32" => "ia32",
        _ => return Err("Install lua-language-server on PATH for this architecture".into()),
    };
    let name = format!("lua-language-server-{LUALS}-{platform}-{cpu}");
    let binary = format!("{name}/bin/lua-language-server{exe}");
    // 0.1.4 used the release tag alone in the download directory name.
    let legacy = format!("lua-language-server-{LUALS}/bin/lua-language-server{exe}");
    if !Path::new(&binary).is_file() && Path::new(&legacy).is_file() {
        return host_path(&legacy);
    }
    if !Path::new(&binary).is_file() {
        zed::set_language_server_installation_status(
            id,
            &zed::LanguageServerInstallationStatus::Downloading,
        );
        let url = format!("https://github.com/LuaLS/lua-language-server/releases/download/{LUALS}/{name}.{suffix}");
        zed::download_file(&url, &name, format)?;
    }
    if platform != "win32" {
        zed::make_file_executable(&binary)?;
    }
    host_path(&binary)
}

// Keep map-valued settings (e.g. runtime.special) intact. A workspace
// setting takes precedence over an initialization option; arrays replace.
fn merge(target: &mut Value, value: &Value) {
    if let (Some(dst), Some(src)) = (target.as_object_mut(), value.as_object()) {
        for (key, val) in src {
            merge(dst.entry(key.clone()).or_insert(Value::Null), val);
        }
    } else {
        *target = value.clone();
    }
}

fn put(target: &mut Value, path: &str, value: &Value) {
    if !target.is_object() {
        *target = json!({});
    }
    if let Some((head, tail)) = path.split_once('.') {
        put(&mut target[head], tail, value);
    } else {
        merge(&mut target[path], value);
    }
}

fn lua_settings(init: Option<&Value>, settings: Option<&Value>) -> Value {
    let mut result = json!({});
    for source in [init, settings].into_iter().flatten() {
        if let Some(lua) = source.get("Lua").and_then(Value::as_object) {
            for (key, val) in lua {
                put(&mut result["Lua"], key, val);
            }
        }
        if let Some(entries) = source.as_object() {
            for (key, val) in entries {
                if let Some(path) = key.strip_prefix("Lua.") {
                    put(&mut result["Lua"], path, val);
                }
            }
        }
        if let Some(assoc) = source
            .get("files.associations")
            .or_else(|| source.pointer("/files/associations"))
        {
            merge(&mut result["files.associations"], assoc);
        }
    }
    result
}

impl zed::Extension for DefoldExtension {
    fn new() -> Self {
        Self
    }

    fn language_server_command(
        &mut self,
        id: &LanguageServerId,
        tree: &zed::Worktree,
    ) -> Result<zed::Command> {
        let binary = luals(id, tree)?;
        let command = match helper(id, tree) {
            Ok(command) => command,
            Err(reason) => {
                eprintln!("zed-defold: helper unavailable ({reason}); starting ordinary LuaLS");
                return Ok(zed::Command {
                    command: binary,
                    args: vec![],
                    env: Default::default(),
                });
            }
        };
        let lsp = LspSettings::for_worktree(id.as_ref(), tree)?;
        let init = lsp.initialization_options.as_ref();
        let mut settings = init
            .and_then(|v| v.get("defold"))
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));
        settings["luaSettings"] = lua_settings(init, lsp.settings.as_ref());
        Ok(zed::Command {
            command,
            // Zed can replace the argument vector with lsp.*.binary.arguments.
            // Keep our private launch context separate. All argv go to LuaLS.
            args: vec![],
            env: vec![(
                "DEFOLD_ZED_LAUNCH".into(),
                json!({
                    "binary": binary, "worktree": tree.root_path(),
                    "cache": host_path("defold-cache")?, "settings": settings
                })
                .to_string(),
            )],
        })
    }

    fn language_server_workspace_configuration(
        &mut self,
        id: &LanguageServerId,
        tree: &zed::Worktree,
    ) -> Result<Option<Value>> {
        let lsp = LspSettings::for_worktree(id.as_ref(), tree)?;
        let normalized = lua_settings(lsp.initialization_options.as_ref(), lsp.settings.as_ref());
        let mut settings = lsp.settings.unwrap_or_else(|| json!({}));
        merge(&mut settings, &normalized);
        Ok(Some(settings))
    }
}

zed::register_extension!(DefoldExtension);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_override_init_without_losing_other_lua_options() {
        let init = json!({"Lua": {"hint.enable": true, "workspace": {"library": ["old"]}, "runtime": {"special": {"include":"require"}}}, "defold": {"version":"stable"}});
        let settings = json!({"Lua.workspace.library": ["user/lib"], "Lua": {"hint": {"paramName":"All"}}, "files.associations": {"*.ext":"lua"}, "other":"private"});
        assert_eq!(
            lua_settings(Some(&init), Some(&settings)),
            json!({"Lua":{"hint":{"enable":true,"paramName":"All"},"workspace":{"library":["user/lib"]},"runtime":{"special":{"include":"require"}}}, "files.associations":{"*.ext":"lua"}})
        );
        assert_eq!(lua_settings(None, None), json!({}));
    }
}
