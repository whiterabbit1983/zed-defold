mod engine_api;

use std::{collections::HashMap, path::Path};
use zed_extension_api::{self as zed, settings::LspSettings, LanguageServerId, Result};

use zed::serde_json::{json, Value};

#[derive(Default)]
struct DefoldExtension {
    // Only official, versioned API folders inside the extension work directory.
    engine_dirs: HashMap<String, String>,
}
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

// The optional external CLI writes this marker only when the user runs it.
// Never accept a path or a command from a project marker.
fn preparation(text: Option<&str>) -> Option<bool> {
    let value: Value = zed::serde_json::from_str(text?).ok()?;
    if value.get("schema")?.as_u64()? != 1 {
        return None;
    }
    value.get("engine")?.as_bool()
}

fn configuration(user: &Value, extra: &[String]) -> Value {
    let mut result = json!({
        "Lua": {
            "runtime": {"version":"Lua 5.1", "special":{"include":"require"}},
            "diagnostics": {
                "globals": ["init","final","update","fixed_update","late_update","on_input","on_message","on_reload"],
                "disable": ["lowercase-global","undefined-global","trailing-space"]
            },
            "workspace": {"checkThirdParty":false, "ignoreDir":[".git",".internal",".defold","build"]},
            "completion": {"enable":true,"keywordSnippet":"Both","callSnippet":"Both"},
            "hint": {"enable":true,"setType":true,"paramName":"All"},
            "hover": {"enable":true,"viewString":true,"viewNumber":true},
            "semantic": {"enable":true}
        },
        "files.associations": {"*.script":"lua","*.gui_script":"lua","*.render_script":"lua"}
    });
    merge(&mut result, user);
    // LuaLS applies its worktree ignore list to file creation events. Do not
    // exclude an active prepared library, or live additions will be missed.
    let generated = if !extra.iter().any(|s| s == ".defold-zed/library") {
        &[".defold-zed"][..]
    } else if extra.iter().any(|s| s == ".defold-zed/engine") {
        &[".defold-zed/cache"][..]
    } else {
        &[".defold-zed/cache", ".defold-zed/engine"][..]
    };
    if let Some(ignore) = result["Lua"]["workspace"]["ignoreDir"].as_array_mut() {
        for path in generated {
            let value = Value::String((*path).into());
            if !ignore.contains(&value) {
                ignore.push(value);
            }
        }
    }
    let mut libs = result
        .pointer("/Lua/workspace/library")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for path in extra {
        let value = Value::String(path.clone());
        if !libs.contains(&value) {
            libs.push(value);
        }
    }
    result["Lua"]["workspace"]["library"] = Value::Array(libs);
    result
}

#[derive(PartialEq, Debug)]
enum Engine<'a> {
    Official(Option<&'a str>),
    Prepared,
    Unavailable(&'static str),
}
fn select_engine(opts: &Value, prepared: Option<bool>) -> Engine<'_> {
    match opts.get("version") {
        Some(Value::String(v)) if v != "auto" => return Engine::Official(Some(v)),
        None | Some(Value::String(_)) => (),
        _ => {
            return Engine::Unavailable(
                "version must be a release number, an engine SHA, or stable",
            )
        }
    }
    if prepared == Some(true) {
        return Engine::Prepared;
    }
    if opts.get("editorPath").is_some() || opts.get("apiPath").is_some() {
        return Engine::Unavailable("Zed does not read editorPath or apiPath. Pin a version, run the preparation CLI manually, or configure a LuaLS library yourself.");
    }
    Engine::Official(None)
}

impl zed::Extension for DefoldExtension {
    fn new() -> Self {
        Self::default()
    }

    fn language_server_command(
        &mut self,
        id: &LanguageServerId,
        tree: &zed::Worktree,
    ) -> Result<zed::Command> {
        // LuaLS itself is the only program launched by the extension.
        Ok(zed::Command {
            command: luals(id, tree)?,
            args: vec![],
            env: Default::default(),
        })
    }

    fn language_server_workspace_configuration(
        &mut self,
        id: &LanguageServerId,
        tree: &zed::Worktree,
    ) -> Result<Option<Value>> {
        let lsp = LspSettings::for_worktree(id.as_ref(), tree)?;
        let init = lsp.initialization_options.as_ref();
        let normalized = lua_settings(init, lsp.settings.as_ref());
        let mut settings = lsp.settings.unwrap_or_else(|| json!({}));
        if tree.read_text_file("game.project").is_err() {
            merge(&mut settings, &normalized);
            return Ok(Some(settings));
        }
        let marker = tree.read_text_file(".defold-zed/prepared.json").ok();
        let prepared = preparation(marker.as_deref());
        let mut paths = Vec::new();
        if prepared.is_some() {
            paths.push(".defold-zed/library".into());
        }
        let opts = init.and_then(|v| v.get("defold")).unwrap_or(&Value::Null);
        match select_engine(opts, prepared) {
            Engine::Prepared => paths.push(".defold-zed/engine".into()),
            Engine::Unavailable(message) => eprintln!("zed-defold: {message}"),
            Engine::Official(version) => {
                let key = version.unwrap_or("stable");
                if let Some(path) = self.engine_dirs.get(key) {
                    paths.push(path.clone());
                } else {
                    match engine_api::library(id, version) {
                        Ok(path) => {
                            self.engine_dirs.insert(key.to_owned(), path.clone());
                            paths.push(path);
                        }
                        Err(e) => eprintln!("zed-defold: cannot load engine API ({key}): {e}"),
                    }
                }
            }
        }
        merge(&mut settings, &configuration(&normalized, &paths));
        Ok(Some(settings))
    }
}

zed::register_extension!(DefoldExtension);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_marker_cannot_supply_external_paths_or_programs() {
        assert_eq!(
            preparation(Some(r#"{"schema":1,"engine":"/outside"}"#)),
            None
        );
        assert_eq!(preparation(Some(r#"{"schema":2,"engine":true}"#)), None);
        assert_eq!(
            preparation(Some(r#"{"schema":1,"engine":false,"path":"/outside"}"#)),
            Some(false)
        );
    }

    #[test]
    fn engine_choice_never_probes_an_editor_or_a_local_directory() {
        assert_eq!(select_engine(&json!({}), None), Engine::Official(None));
        assert_eq!(select_engine(&json!({}), Some(true)), Engine::Prepared);
        assert_eq!(
            select_engine(&json!({"version":"1.14.1"}), Some(true)),
            Engine::Official(Some("1.14.1"))
        );
        for k in ["editorPath", "apiPath"] {
            assert!(matches!(
                select_engine(&json!({k:"/outside"}), None),
                Engine::Unavailable(_)
            ));
        }
    }

    #[test]
    fn generated_libraries_extend_user_libraries_without_replacing_preferences() {
        let user = json!({"Lua":{"hint":{"enable":false},"workspace":{"library":["user", ".defold-zed/library"]}}});
        let config = configuration(&user, &[".defold-zed/library".into(), "engine".into()]);
        assert_eq!(
            config["Lua"]["workspace"]["library"],
            json!(["user", ".defold-zed/library", "engine"])
        );
        assert_eq!(config["Lua"]["hint"]["enable"], false);
        let ignored = config["Lua"]["workspace"]["ignoreDir"].as_array().unwrap();
        assert!(ignored.contains(&json!(".defold-zed/engine")));
        assert!(!ignored.contains(&json!(".defold-zed")));
        assert_eq!(config["Lua"]["runtime"]["special"]["include"], "require");
    }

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
