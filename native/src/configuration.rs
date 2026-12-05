//! LuaLS --configpath overrides both the client settings and .luarc. Only set
//! keys we own. Yield to explicit .luarc values and union the library paths.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Map, Value};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

// LuaLS accepts nested, dotted and mixed keys; a .luarc can omit the Lua prefix.
fn lookup<'a>(obj: &'a Value, key: &str) -> Option<&'a Value> {
    if let Some(value) = obj.get(key) {
        return Some(value);
    }
    key.match_indices('.')
        .rev()
        .find_map(|(i, _)| lookup(obj.get(&key[..i])?, &key[i + 1..]))
}
fn setting<'a>(config: &'a Value, key: &str) -> Option<&'a Value> {
    lookup(config, key).or_else(|| lookup(config, key.strip_prefix("Lua.")?))
}

pub fn read_rc(worktree: &Path) -> Result<Value> {
    for name in [".luarc.json", ".luarc.jsonc"] {
        let path = worktree.join(name);
        let meta = match fs::metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        ensure!(
            meta.is_file() && meta.len() <= 1024 * 1024,
            "{name} is not a regular settings file below 1 MiB"
        );
        let mut text = String::new();
        fs::File::open(path)?
            .take(1024 * 1024 + 1)
            .read_to_string(&mut text)?;
        ensure!(text.len() <= 1024 * 1024, "{name} exceeds size limit");
        return jsonc_parser::parse_to_serde_value(
            text.trim_start_matches('\u{feff}'),
            &Default::default(),
        )
        .with_context(|| format!("invalid {name}"));
    }
    Ok(Value::Null)
}

pub fn generate(libraries: &[PathBuf], settings: &Value, rc: &Value) -> Value {
    let defaults = json!({
        "Lua.runtime.version": "Lua 5.1",
        "Lua.runtime.special": {"include":"require"},
        "Lua.workspace.ignoreDir": [".git", ".internal", ".defold", "build"],
        "Lua.workspace.checkThirdParty": false,
        "Lua.diagnostics.globals": ["init", "final", "update", "fixed_update", "late_update", "on_input", "on_message", "on_reload"],
        "Lua.diagnostics.disable": ["lowercase-global", "undefined-global", "trailing-space"],
        "Lua.completion.enable": true,
        "Lua.completion.keywordSnippet": "Both",
        "Lua.completion.callSnippet": "Both",
        "Lua.hint.enable": true,
        "Lua.hint.setType": true,
        "Lua.hint.paramName": "All",
        "Lua.hover.enable": true,
        "Lua.hover.viewString": true,
        "Lua.hover.viewNumber": true,
        "Lua.semantic.enable": true,
        "files.associations": {"*.script": "lua", "*.gui_script": "lua", "*.render_script": "lua"}
    });
    let mut out = Map::new();
    for (key, default) in defaults.as_object().unwrap() {
        // LuaLS itself watches and interprets these project settings. Do not
        // copy arbitrary project instructions into the higher-priority config.
        if setting(rc, key).is_none() {
            let value = match (default.as_object(), setting(settings, key)) {
                (Some(base), Some(Value::Object(custom))) => {
                    let mut merged = base.clone();
                    merged.extend(custom.clone());
                    Value::Object(merged)
                }
                (_, custom) => custom.unwrap_or(default).clone(),
            };
            out.insert(key.clone(), value);
        }
    }
    let mut paths = Vec::new();
    for value in [
        setting(settings, "Lua.workspace.library"),
        setting(rc, "Lua.workspace.library"),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_array)
    .flatten()
    {
        if value.is_string() && !paths.contains(value) {
            paths.push(value.clone());
        }
    }
    for path in libraries {
        let v = json!(path);
        if !paths.contains(&v) {
            paths.push(v);
        }
    }
    out.insert("Lua.workspace.library".into(), Value::Array(paths));
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_defaults_and_explicit_settings() {
        let user = json!({"Lua":{"hint":{"enable":false},"workspace.library":["user"]},"files.associations":{"*.custom":"lua"}});
        let rc = json!({"diagnostics.disable":[], "Lua.workspace":{"library":["user","local"]}});
        let cfg = generate(&[PathBuf::from("engine")], &user, &rc);
        assert_eq!(cfg["Lua.hint.enable"], false);
        assert_eq!(cfg["files.associations"]["*.custom"], "lua");
        assert_eq!(cfg["files.associations"]["*.gui_script"], "lua");
        assert_eq!(cfg["Lua.runtime.special"]["include"], "require");
        assert_eq!(cfg["Lua.completion.callSnippet"], "Both");
        assert!(cfg.get("Lua.diagnostics.disable").is_none());
        assert_eq!(
            cfg["Lua.workspace.library"],
            json!(["user", "local", "engine"])
        );
    }
    #[test]
    fn reads_project_jsonc() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        fs::write(
            tmp.path().join(".luarc.jsonc"),
            "{ // custom\n \"workspace.library\":[\"vendor\",], }",
        )?;
        assert_eq!(read_rc(tmp.path())?["workspace.library"][0], "vendor");
        Ok(())
    }
}
