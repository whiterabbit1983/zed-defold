# Defold for Zed

Edit Defold `.script`, `.gui_script`, `.render_script`, and `.lua` files with Lua syntax highlighting, completion, signatures, and hover documentation. Zed starts Lua Language Server (LuaLS) directly. You do not need a helper to get engine completions such as `go.get_position`.

## Install and open a game

In Zed's Extensions view, search for **Defold**, install it, and check the listed version. These instructions describe 0.2.0. Open the **directory containing `game.project`** as the worktree, not its parent or its `scripts/` folder. Open a `.script` file. Allow network access for the first LuaLS and engine API downloads. No runtime build tools are required.

For a development checkout, clone [the repository](https://github.com/whiterabbit1983/zed-defold), install stable Rust and the platform build tools, and run `rustup target add wasm32-wasip1`. In Zed, run `zed: install dev extension` and select the checkout root, not `native/`.

## Engine API and access

The WASM extension checks `game.project` and `.defold-zed/prepared.json` through Zed's `Worktree::read_text_file` API. It does not search parent folders, nested games, or installed editors. It neither downloads nor starts a host wrapper. For an unprepared game it uses the official stable Defold API by default and stores the annotations in the extension work directory.

To pin the API, merge this setting into the game's `.zed/settings.json` and restart the language server:

```json
{
  "lsp": {
    "lua-language-server": {
      "initialization_options": {
        "defold": { "version": "1.14.1" }
      }
    }
  }
}
```

Use a release version, a full engine SHA, or `stable`. The built-in downloader reads official `doc/*.lua` annotations. If an older archive only contains JSON documentation, use `prepare --version VERSION` below and remove the Zed version override to use the prepared engine; the extension will not silently substitute a newer API. The extension does not open paths from `editorPath` or `apiPath`. If you used one of those prototype settings, remove it to use stable, pin a version, or prepare the engine with the CLI below. Without a pin or a prepared engine, a leftover path setting produces a warning instead of silently switching you to the wrong API.

## Optional: prepare project libraries

**Engine APIs only?** Skip this section. For project dependencies, the extension installs the **Defold: Refresh Library Completions** task for every game. Install the [preparation CLI](#install-the-preparation-cli) once on your machine; you do not need to copy a task into each project.

### After adding or updating a dependency

1. In Defold, run **Project → Fetch Libraries** and wait for it to finish.
2. Focus a `.script` in Zed. Open the command palette, type `task: spawn`, and press Enter. In the **task picker that opens**, type `Refresh` and select **Defold: Refresh Library Completions**.
3. When the task finishes, return to the script and run **editor: restart language server** from the command palette. You do not need to reinstall the extension or restart Zed.

Restarting alone does not import newly fetched libraries: the CLI reads Defold's cached archives, and LuaLS reads the prepared files. After removing a dependency, repeat steps 2 and 3. No background watcher is required.

### Install the preparation CLI

GitHub releases may provide optional CLI binaries. To build and install it instead, run this from the extension checkout with Rust and Cargo installed:

```sh
cargo install --locked --path native
```

### If the task is missing or appears twice

- **Not listed:** Check that you are using the 0.2.0 build with the [bundled task](languages/defold/tasks.json), not 0.1.4. Open the folder containing `game.project` and check that the active file's language in the status bar is **Defold**, not Lua. Look in the task picker, not the command palette.
- **Listed twice:** If you previously added this task yourself, open **zed: open tasks** (global) or **zed: open project tasks** (this game). Remove only the redundant task entry. Keep any custom variant you need under a different label.
- **Listed but fails to start:** Open Zed's terminal and run `defold-zed-helper --version`. If it is not found, install the CLI or fix PATH, then reopen Zed.

Make sure `defold-zed-helper` is on the PATH visible to Zed (for a Cargo installation, this usually means adding Cargo's `bin` directory to PATH). If you need a custom executable path or an explicit engine version, use **zed: open project tasks** to add a separately named copy. For example, set its `args` to `["prepare", "--version", "1.14.1"]`. The optional Bob build tasks below still require separate setup.

Run `defold-zed-helper prepare` from the game root, or pass the root explicitly. The command syntax is:

```text
defold-zed-helper prepare [--watch] [--project PATH] [--editor-path PATH | --version VERSION]
```

The CLI writes generated files to `.defold-zed/library` and, when needed, `.defold-zed/engine` in the game. The CLI writes a marker such as `{"schema":1,"engine":false}` to `.defold-zed/prepared.json`. For a valid marker, the extension includes the fixed `.defold-zed/library` directory. It reads no paths from the marker. With `"engine":true`, it uses the fixed `.defold-zed/engine` directory instead of the default stable API. An explicit Zed version or SHA takes precedence over that prepared engine. If you prefer live updates, you can optionally leave `prepare --watch` running in a terminal after the initial setup. A binary-only dependency needs a `.script_api` or LuaLS annotations to supply signatures. The extension does not install the CLI or start it in the background. Selecting the task explicitly runs the CLI. For live additions, do not exclude `.defold-zed/library` in LuaLS. If you add `.defold-zed/` to the game's root `.gitignore`, LuaLS may miss newly created files. Restart the language server after the change, or set `lsp.lua-language-server.settings.Lua.workspace.useGitIgnore` to `false` for that game and configure any required exclusions in `ignoreDir`.

## Upgrading from 0.1.4

- Keep your settings and cache. The server ID is still `lua-language-server` and the language name is still `Defold`. Existing hint, completion, diagnostic, and `include`-as-`require` defaults are retained. Paths in `lsp.lua-language-server.settings.Lua.workspace.library` in Zed merge with the extension libraries. If `.luarc.json` or `.luarc.jsonc` explicitly sets `workspace.library`, LuaLS can use it instead of the merged list. Remove that key from the LuaLS file and move your paths to the Zed setting.
- The extension looks for `lua-language-server` on `PATH` before using its cached or downloaded binary. A matching 0.1.4 LuaLS binary can be reused; the old third-party annotations are not an official engine API cache. The LuaLS 3.19.2 download targets are macOS and Linux x64/arm64, and Windows x64/ia32. On Windows arm64, supply LuaLS on `PATH`.
- A Zed `binary.path` override selects the server executable directly: point it to LuaLS, **not** to the prepare CLI. `binary.arguments` and `binary.env` apply to LuaLS. A custom `--configpath` can affect which LuaLS settings take effect.
- Open the game root, type `go.` in a script, and look for `get_position`. If only a dependency's symbols are missing, fetch and prepare the libraries as described above.

Tree-sitter provides syntax highlighting. For semantic highlighting, merge `"languages": { "Defold": { "semantic_tokens": "combined" } }` into Zed settings. If a `.lua` file opens as another language, select **Defold** in the language picker or set `"file_types": { "Defold": ["*.lua"] }`.

## Optional: build tasks

Tasks and snippets are separate from engine indexing. To build a game, install Java compatible with your version of [Bob](https://defold.com/manuals/bob/) and get a matching `bob.jar` from [Defold releases](https://github.com/defold/defold/releases) or your Defold installation. Set `BOB_JAR` to its absolute path in the environment visible to Zed. Verify with `java -jar "$BOB_JAR" --version` (PowerShell: `java -jar "$env:BOB_JAR" --version`). Neither Java nor Bob is needed just to edit scripts.

1. Open the directory containing `game.project` as the worktree. The task template runs from `$ZED_WORKTREE_ROOT`.
2. Open [defold-tasks.json](defold-tasks.json). Copy its **array of task objects**, not the surrounding `{"tasks": ...}` object, into `.zed/tasks.json` in the game directory. If the file exists, append the desired objects to its array. The installer scripts copy the template rather than converting it and can overwrite an existing task file.
3. Adapt the arguments for your environment. The template includes `--email` and `--auth`; remove both flags and their values for builds that do not need credentials. Otherwise set `DEFOLD_EMAIL` and `DEFOLD_AUTH` outside the repository. The Android task references `ANDROID_KEYSTORE`, `ANDROID_KEYSTORE_PASS`, and `ANDROID_KEYSTORE_ALIAS`; the iOS task uses `IOS_IDENTITY` and `IOS_PROVISIONING`. Check your Bob version's signing requirements before running these tasks.
4. Run `task: spawn` in the command palette and select a **Defold:** task: resolve dependencies, clean (`distclean`), build, or bundle. The bundle templates target `js-web`, `x86_64-win32`, `arm64-macos`, `x86_64-linux`, `arm64-android`, and `arm64-ios`. These are **game bundle targets**, independent of the host binaries listed above.

Alternatively, run Bob directly from the game directory, for example `java -jar "$BOB_JAR" resolve build` in Bash. No Zed task file is needed for this command.

## Optional: code snippets

The checkout contains [defold-snippets.json](defold-snippets.json), a collection of 27 snippets. The current manifest does not register that file. Installing the extension or the native helper alone does not install these snippets.

In the command palette, run `snippets: configure snippets` and select **Defold**. Copy the contents of `defold-snippets.json` into the language's snippet file. If you already have snippets, merge the named entries instead of replacing the file. This method uses the snippet directory for your active Zed configuration without relying on the installer scripts. Open a `.script` file, type `init`, and select the snippet to insert a lifecycle function. Other prefixes include `gui_on_input`, `factory_create`, `class`, and `script_template`.

## Release process

See the [registry release checklist](docs/registry-release.md) and [direct language server verification](docs/direct-server-test.md).

## License

[Apache-2.0](LICENSE)
