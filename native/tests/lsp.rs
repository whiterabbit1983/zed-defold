//! Set LUALS_BIN to run against a real LuaLS. DEFOLD_VERSION selects a real API bundle.
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::{
    env,
    ffi::OsStr,
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use zip::{write::SimpleFileOptions, ZipWriter};

const TEXT: &str = "local a = go.get_position\nlocal b = my_native.test_call\n";

fn file_uri(path: &Path) -> Result<String> {
    let mut path = path.to_str().context("non-UTF8 temp path")?.to_owned();
    if cfg!(windows) {
        path = path.replace('\\', "/");
    }
    let mut uri = String::from("file://");
    if !path.starts_with('/') {
        uri.push('/');
    }
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~:".contains(&b) {
            uri.push(char::from(b));
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    Ok(uri)
}

fn read_message(reader: &mut impl BufRead) -> Result<Value> {
    let mut length: Option<usize> = None;
    loop {
        let mut line = String::new();
        ensure!(reader.read_line(&mut line)? != 0, "LuaLS closed stdout");
        if line.trim().is_empty() {
            break;
        }
        let (key, val) = line.split_once(':').context("invalid LSP header")?;
        if key.eq_ignore_ascii_case("Content-Length") {
            length = Some(val.trim().parse()?);
        }
    }
    let mut data = vec![0; length.context("missing Content-Length")?];
    reader.read_exact(&mut data)?;
    Ok(serde_json::from_slice(&data)?)
}

struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    messages: Receiver<Result<Value>>,
    id: u64,
    doc: Value,
}

impl Client {
    fn open(lua: &OsStr, root: &Path, cache: &Path, opts: Value, folder: bool) -> Result<Self> {
        Self::open_file(lua, root, cache, opts, folder, &root.join("main.script"))
    }
    fn open_file(
        lua: &OsStr,
        root: &Path,
        cache: &Path,
        opts: Value,
        folder: bool,
        file: &Path,
    ) -> Result<Self> {
        let uri = file_uri(root)?;
        let doc = json!({"uri":file_uri(file)?});
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_defold-zed-helper"));
        if folder {
            // Exactly the wrapper protocol used by Zed, including a user's
            // binary.arguments replacing the extension's empty argument list.
            cmd.env(
                "DEFOLD_ZED_LAUNCH",
                json!({"binary":Path::new(lua),"worktree":root,"cache":cache,"settings":opts})
                    .to_string(),
            )
            .arg("--loglevel=warn");
        } else {
            cmd.env_remove("DEFOLD_ZED_LAUNCH")
                .arg(lua)
                .arg(root)
                .arg(cache)
                .arg(opts.to_string());
        }
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let stdin = child.stdin.take();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (tx, messages) = mpsc::channel();
        thread::spawn(move || loop {
            let msg = read_message(&mut stdout);
            let finished = msg.is_err();
            if tx.send(msg).is_err() || finished {
                break;
            }
        });
        let mut client = Self {
            child,
            stdin,
            messages,
            id: 0,
            doc,
        };
        let mut init = json!({"processId":std::process::id(), "rootUri":uri, "capabilities":{}});
        if folder {
            init["workspaceFolders"] = json!([{"uri":uri,"name":"Smoke"}]);
        }
        client.request("initialize", init)?;
        client.notify("initialized", json!({}))?;
        client.notify(
            "textDocument/didOpen",
            json!({"textDocument":{
                "uri":client.doc["uri"], "languageId":"lua", "version":1, "text":TEXT
            }}),
        )?;
        Ok(client)
    }
    fn send(&mut self, mut msg: Value) -> Result<()> {
        msg["jsonrpc"] = json!("2.0");
        let body = serde_json::to_vec(&msg)?;
        let stdin = self.stdin.as_mut().context("closed stdin")?;
        write!(stdin, "Content-Length: {}\r\n\r\n", body.len())?;
        stdin.write_all(&body)?;
        Ok(stdin.flush()?)
    }
    fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        self.send(json!({"method":method,"params":params}))
    }
    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.id += 1;
        self.send(json!({"id":self.id,"method":method,"params":params}))?;
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let msg = self
                .messages
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .with_context(|| format!("waiting for {method}"))?
                .with_context(|| format!("reading reply to {method}"))?;
            if msg.get("method").is_some() && msg.get("id").is_some() {
                self.send(json!({"id":msg["id"],"result":null}))?;
            } else if msg["id"].as_u64() == Some(self.id) {
                ensure!(msg.get("error").is_none(), "{method}: {}", msg["error"]);
                return Ok(msg["result"].clone());
            }
        }
    }
    fn expect(&mut self, line: usize, label: &str, present: bool) -> Result<()> {
        let character = TEXT.lines().nth(line).unwrap().find('.').unwrap() + 1;
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            let result = self.request(
                "textDocument/completion",
                json!({"textDocument":self.doc,"position":{ "line":line,"character":character }}),
            )?;
            let labels: Vec<_> = result
                .get("items")
                .unwrap_or(&result)
                .as_array()
                .into_iter()
                .flatten()
                .filter(|item| matches!(item["kind"].as_u64(), Some(2 | 3)))
                .filter_map(|item| item["label"].as_str()?.split('(').next())
                .collect();
            if labels.contains(&label) == present {
                return Ok(());
            }
            ensure!(
                Instant::now() < deadline,
                "expected {label} present={present}; got {:?}",
                &labels[..labels.len().min(15)]
            );
            thread::sleep(Duration::from_millis(500));
        }
    }
    fn close(mut self) -> Result<()> {
        self.request("shutdown", Value::Null)?;
        self.notify("exit", Value::Null)?;
        self.stdin.take();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait()? {
                ensure!(status.success(), "helper exited: {status}");
                return Ok(());
            }
            thread::sleep(Duration::from_millis(50));
        }
        bail!("helper did not exit after shutdown")
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
#[ignore = "requires LUALS_BIN pointing to a real LuaLS"]
fn ambiguous_worktree_keeps_ordinary_lua_without_fetching_an_engine() -> Result<()> {
    let lua = env::var_os("LUALS_BIN").context("set LUALS_BIN")?;
    let tmp = tempfile::tempdir()?;
    let root = dunce::canonicalize(tmp.path())?;
    let cache = root.join("cache");
    for sub in ["one", "two"] {
        fs::create_dir(root.join(sub))?;
        fs::write(root.join(sub).join("game.project"), "[project]\n")?;
        fs::write(root.join(sub).join("foo.script_api"), "- name: my_native\n  type: table\n  members:\n  - name: test_call\n    type: function\n")?;
    }
    fs::write(
        root.join("local.lua"),
        "go = {}\nfunction go.local_only() end\n",
    )?;
    let mut client = Client::open(&lua, &root, &cache, json!({"version":"invalid"}), true)?;
    client.expect(0, "local_only", true)?;
    client.expect(1, "test_call", false)?;
    client.close()?;
    ensure!(
        !cache.exists(),
        "ambiguous worktree must not initialize a Defold cache"
    );
    Ok(())
}

#[test]
#[ignore = "requires LUALS_BIN pointing to a real LuaLS"]
fn worktree_above_and_below_project_and_user_libraries() -> Result<()> {
    let lua = env::var_os("LUALS_BIN").context("set LUALS_BIN")?;
    let tmp = tempfile::tempdir()?;
    let base = dunce::canonicalize(tmp.path())?;
    let outer = base.join("workspace");
    let game = outer.join("games/demo");
    let scripts = game.join("scripts");
    let file = scripts.join("main.script");
    let cache = base.join("cache");
    let engine = base.join("engine");
    let user = base.join("user");
    let local = base.join("local");
    for p in [&scripts, &engine, &user, &local] {
        fs::create_dir_all(p)?;
    }
    fs::write(game.join("game.project"), "[project]\n")?;
    fs::write(&file, TEXT)?;
    fs::write(
        engine.join("go.lua"),
        "---@meta\ngo = {}\nfunction go.get_position() end\n",
    )?;
    fs::write(
        game.join("native.script_api"),
        "- name: my_native\n  type: table\n  members:\n  - name: test_call\n    type: function\n",
    )?;
    fs::write(
        user.join("user.lua"),
        "---@meta\nfunction my_native.from_user() end\n",
    )?;
    fs::write(
        local.join("local.lua"),
        "---@meta\nfunction my_native.from_rc() end\n",
    )?;
    fs::write(
        game.join("sibling.lua"),
        "function my_native.from_sibling() end\n",
    )?;
    for wt in [&outer, &scripts] {
        fs::write(
            wt.join(".luarc.jsonc"),
            format!(
                "// LuaLS library from an existing workspace\n{}",
                json!({"workspace.library":[local]})
            ),
        )?;
        let mut client = Client::open_file(
            &lua,
            wt,
            &cache,
            json!({"apiPath":engine,"luaSettings":{"Lua":{"workspace":{"library":[user]}}}}),
            true,
            &file,
        )?;
        for (line, label) in [
            (0, "get_position"),
            (1, "test_call"),
            (1, "from_user"),
            (1, "from_rc"),
            (1, "from_sibling"),
        ] {
            client
                .expect(line, label, true)
                .with_context(|| format!("worktree {}", wt.display()))?;
        }
        client.close()?;
    }
    Ok(())
}

#[test]
#[ignore = "requires LUALS_BIN pointing to a real LuaLS"]
fn completion_and_live_removal() -> Result<()> {
    let lua = env::var_os("LUALS_BIN").context("set LUALS_BIN to an absolute executable")?;
    let tmp = tempfile::tempdir()?;
    // Match real workspace URIs even when the OS temp directory is a symlink.
    #[cfg(unix)]
    let base = tmp.path().canonicalize()?;
    #[cfg(not(unix))]
    let base = tmp.path();
    let root = base.join("game");
    let api = base.join("api");
    let cache = base.join("cache");
    let libs = root.join(".internal/lib");
    fs::create_dir_all(&libs)?;
    fs::create_dir(&api)?;
    fs::write(
        api.join("go.lua"),
        "---@meta\ngo = {}\nfunction go.get_position() end\n",
    )?;
    let url = "https://example.invalid/library.zip";
    fs::write(
        root.join("game.project"),
        format!("[project]\ndependencies#0 = {url}\n"),
    )?;
    let file = fs::File::create(libs.join(format!("{:x}-etag.zip", Sha1::digest(url.as_bytes()))))?;
    let mut zip = ZipWriter::new(file);
    zip.start_file("game.project", SimpleFileOptions::default())?;
    zip.write_all(b"[library]\ninclude_dirs = extension\n")?;
    zip.start_file("extension/native.script_api", SimpleFileOptions::default())?;
    zip.write_all(
        b"- name: my_native\n  type: table\n  members:\n  - name: test_call\n    type: function\n",
    )?;
    zip.finish()?;
    fs::write(root.join("main.script"), TEXT)?;
    let local = json!({"apiPath":api});
    let (opts, older) = match env::var("DEFOLD_VERSION").ok().filter(|s| !s.is_empty()) {
        Some(v) => (json!({"version":v}), json!({"version":"1.13.1"})),
        None => (local.clone(), local),
    };
    let mut first = Client::open(&lua, &root, &cache, opts, true)?;
    first.expect(0, "get_position", true)?;
    first.expect(1, "test_call", true)?;
    let hover = first.request(
        "textDocument/hover",
        json!({"textDocument":first.doc,"position":{"line":1,"character":22}}),
    )?;
    ensure!(
        hover.to_string().contains("test_call"),
        "unexpected hover: {hover}"
    );
    let line = TEXT.lines().nth(1).unwrap();
    let tokens = first.request("textDocument/semanticTokens/range",json!({"textDocument":first.doc,"range":{"start":{"line":1,"character":0},"end":{"line":1,"character":line.len()}}}))?;
    let data: Vec<usize> = serde_json::from_value(tokens["data"].clone())?;
    let (tokens5, remainder) = data.as_chunks::<5>();
    ensure!(remainder.is_empty(), "invalid semantic tokens: {tokens}");
    let (mut row, mut col) = (0, 0);
    let found = tokens5.iter().any(|t| {
        row += t[0];
        col = if t[0] == 0 { col + t[1] } else { t[1] };
        (row, col, t[2]) == (1, line.find("test_call").unwrap(), "test_call".len())
    });
    ensure!(found, "missing semantic token for test_call: {tokens}");

    // Both projects share the engine cache, but not the index.
    let other = base.join("other");
    fs::create_dir(&other)?;
    fs::write(other.join("game.project"), "[project]\n")?;
    let mut second = Client::open(&lua, &other, &cache, older, false)?;
    second.expect(0, "get_position", true)?;
    second
        .expect(1, "test_call", false)
        .context("second project must not index the first project's library")?;
    first.expect(1, "test_call", true)?;
    second.close()?;
    // The dependency is gone from the manifest, but its stale ZIP remains.
    fs::write(root.join("game.project"), "[project]\n")?;
    first
        .expect(1, "test_call", false)
        .context("removed dependency still indexed after game.project changed")?;
    first.close()
}
