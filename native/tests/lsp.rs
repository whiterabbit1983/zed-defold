//! Set LUALS_BIN to run against a real LuaLS.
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
    settings: Value,
}

impl Client {
    fn open(
        lua: &OsStr,
        root: &Path,
        pin: Option<&Path>,
        gitignore_workaround: bool,
    ) -> Result<Self> {
        let uri = file_uri(root)?;
        let doc = json!({"uri":file_uri(&root.join("main.script"))?});
        let mut cmd = Command::new(lua);
        cmd.current_dir(root).arg("--loglevel=warn");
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
            settings: json!({"Lua":{"runtime":{"version":"Lua 5.1","special":{"include":"require"}}, "workspace":{"checkThirdParty":false,"ignoreDir":[".git",".internal",".defold",".defold-zed/cache","build"],"library":[".defold-zed/library",".defold-zed/engine"]}, "semantic":{"enable":true}, "hover":{"enable":true}, "completion":{"enable":true}}, "files.associations":{"*.script":"lua","*.gui_script":"lua","*.render_script":"lua"}}),
            doc,
        };
        // Leave LuaLS's default (true) alone unless the user explicitly opts out.
        if gitignore_workaround {
            client.settings["Lua"]["workspace"]["useGitIgnore"] = json!(false);
        }
        if let Some(pin) = pin {
            let workspace = &mut client.settings["Lua"]["workspace"];
            workspace["ignoreDir"]
                .as_array_mut()
                .unwrap()
                .push(json!(".defold-zed/engine"));
            workspace["library"] = json!([".defold-zed/library", pin]);
        }
        let init = json!({"processId":std::process::id(), "rootUri":uri, "workspaceFolders":[{"uri":uri,"name":"Game"}], "capabilities":{"workspace":{"configuration":true}}});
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
                let result = if msg["method"] == "workspace/configuration" {
                    Value::Array(
                        msg["params"]["items"]
                            .as_array()
                            .context("missing items")?
                            .iter()
                            .map(|item| {
                                let key = item["section"].as_str().unwrap_or("");
                                if let Some(value) = self.settings.get(key) {
                                    return value.clone();
                                }
                                key.split('.').fold(&self.settings, |v, k| &v[k]).clone()
                            })
                            .collect(),
                    )
                } else {
                    Value::Null
                };
                self.send(json!({"id":msg["id"],"result":result}))?;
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
                ensure!(status.success(), "LuaLS exited: {status}");
                return Ok(());
            }
            thread::sleep(Duration::from_millis(50));
        }
        bail!("LuaLS did not exit after shutdown")
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Watch(Child);
impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn prepare(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_defold-zed-helper"));
    cmd.current_dir(root).arg("prepare");
    cmd
}
fn seed_engine(root: &Path, version: &str, name: &str) -> Result<()> {
    let dir = root.join(".defold-zed/cache/engine").join(version);
    fs::create_dir_all(&dir)?;
    fs::write(dir.join(".complete"), "")?;
    fs::write(
        dir.join(name),
        "---@meta\ngo = {}\nfunction go.get_position() end\n",
    )?;
    Ok(())
}
#[test]
fn prepare_selects_only_the_named_project_and_retires_old_outputs() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    fs::write(root.join("game.project"), "")?;
    let sub = root.join("sub");
    fs::create_dir(&sub)?;
    ensure!(!prepare(&sub).status()?.success());
    ensure!(!root.join(".defold-zed").exists());
    let engine = root.join(".defold-zed/engine");
    for (v, name) in [("1.2.3", "old.lua"), ("1.2.4", "new.lua")] {
        seed_engine(root, v, name)?;
        ensure!(prepare(&sub)
            .args(["--version", v, "--project"])
            .arg(root.join("game.project"))
            .status()?
            .success());
        ensure!(engine.join(name).is_file());
    }
    ensure!(!engine.join("old.lua").exists());
    fs::write(engine.join("mine.lua"), "keep")?;
    let rc = "// Existing settings\n{\"workspace\": {\"library\":[\"other\"]}}\n";
    fs::write(root.join(".luarc.jsonc"), rc)?;
    let run = prepare(root).output()?;
    ensure!(run.status.success());
    ensure!(String::from_utf8_lossy(&run.stderr)
        .contains("lsp.lua-language-server.settings.Lua.workspace.library"));
    ensure!(fs::read_to_string(root.join(".luarc.jsonc"))? == rc);
    ensure!(!engine.join("new.lua").exists());
    ensure!(fs::read_to_string(engine.join("mine.lua"))? == "keep");
    ensure!(
        serde_json::from_slice::<Value>(&fs::read(root.join(".defold-zed/prepared.json"))?)?
            == json!({"schema":1,"engine":false})
    );
    Ok(())
}
#[test]
#[ignore = "requires LUALS_BIN pointing to a real LuaLS"]
fn completion_and_live_removal() -> Result<()> {
    live_round_trip(false)
}

#[test]
#[ignore = "requires LUALS_BIN pointing to a real LuaLS"]
fn live_updates_with_user_gitignore_workaround() -> Result<()> {
    live_round_trip(true)
}

fn live_round_trip(gitignore_workaround: bool) -> Result<()> {
    let lua = env::var_os("LUALS_BIN").context("set LUALS_BIN to an absolute executable")?;
    let tmp = tempfile::tempdir()?;
    let root = dunce::canonicalize(tmp.path())?;
    fs::create_dir(root.join(".git"))?;
    // A user who ignores the whole directory can explicitly disable LuaLS's
    // useGitIgnore. Other projects do not need this workaround.
    let rules = if gitignore_workaround {
        ".defold-zed/\n"
    } else {
        "build/\n"
    };
    fs::write(root.join(".gitignore"), rules)?;
    let libs = root.join(".internal/lib");
    fs::create_dir_all(&libs)?;
    seed_engine(&root, "1.2.3", "go.lua")?;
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
    let _watch = Watch(
        prepare(&root)
            .args(["--watch", "--version", "1.2.3"])
            .spawn()?,
    );
    let start = Instant::now();
    while !root.join(".defold-zed/prepared.json").exists() {
        ensure!(
            start.elapsed() < Duration::from_secs(10),
            "prepare did not finish"
        );
        thread::sleep(Duration::from_millis(50));
    }
    // A non-library sibling must stay invisible despite being in the workspace.
    fs::write(
        root.join(".defold-zed/cache/ignored.lua"),
        "function go.hidden_sibling() end\n",
    )?;
    let mut first = Client::open(&lua, &root, None, gitignore_workaround)?;
    first.expect(0, "get_position", true)?;
    first.expect(1, "test_call", true)?;
    first.expect(0, "hidden_sibling", false)?;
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

    // The dependency is gone from the manifest, but its stale ZIP remains.
    fs::write(root.join("game.project"), "[project]\n")?;
    first
        .expect(1, "test_call", false)
        .context("removed dependency still indexed after game.project changed")?;
    fs::write(
        root.join("game.project"),
        format!("[project]\ndependencies#0 = {url}\n"),
    )?;
    first
        .expect(1, "test_call", true)
        .context("restored dependency did not reappear in the running LuaLS")?;
    first.close()?;
    let official = tempfile::tempdir()?;
    fs::write(
        official.path().join("go.lua"),
        "---@meta\ngo = {}\nfunction go.pinned_method() end\n",
    )?;
    let mut pinned = Client::open(&lua, &root, Some(official.path()), gitignore_workaround)?;
    pinned.expect(0, "pinned_method", true)?;
    pinned
        .expect(0, "get_position", false)
        .context("prepared engine leaked into pinned API")?;
    pinned.expect(1, "test_call", true)?;
    pinned.close()
}
