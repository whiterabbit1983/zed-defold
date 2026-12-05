# Defold for Zed

Edit Defold `.script`, `.gui_script`, `.render_script`, and `.lua` files in Zed. The extension adds Lua syntax highlighting and uses Lua Language Server (LuaLS) for completion, signatures, and hover documentation. A native helper supplies annotations for the selected Defold engine and indexes the game's fetched libraries.

## Installation

**Catalog:** Open Zed's Extensions view, search for **Defold**, and install or update the listed version. Check the version in the extensions list. Catalog installation does not require Rust, Git, or Python. The instructions below describe 0.2.0; if the catalog lists an older version, use a development checkout to test 0.2.0.

**Development checkout:** Install Zed, Git, and stable Rust with Cargo via [rustup](https://rustup.rs/). Use the native build tools required by Rust on your platform. In a terminal, run:

```sh
git clone https://github.com/whiterabbit1983/zed-defold.git
cd zed-defold
# Select the revision you want to test before building either component.
rustup target add wasm32-wasip1
cargo install --locked --path native
```

Make sure Zed can find `defold-zed-helper` on `PATH`. Cargo normally installs it in `~/.cargo/bin` (`%USERPROFILE%\.cargo\bin` on Windows). Restart Zed after changing `PATH`. In the command palette, run `zed: install dev extension` and select the repository root, not `native/`. Zed builds the extension; it does not build the native helper. After changing revisions or editing the helper, run `cargo install --locked --force --path native` and reinstall the dev extension from the same checkout.

### First run and platform requirements

Open a trusted game folder and allow network access for any missing downloads. The extension checks `PATH` for `lua-language-server` and `defold-zed-helper` before using its cached binaries. A helper on `PATH` takes precedence even after a catalog update; remove it from Zed's `PATH` to test a release asset. If the matching helper is not cached, the extension requests a version-specific asset from GitHub. If that fails but LuaLS is available, ordinary Lua editing still works without Defold indexing.

| Host | Helper release targets | LuaLS 3.19.2 download targets |
| --- | --- | --- |
| macOS | x64, arm64 | x64, arm64 |
| Linux | x64, arm64 | x64, arm64 |
| Windows | x64, arm64 | x64, ia32 |

On Windows arm64, supply `lua-language-server` on `PATH`. On Windows ia32, a locally built helper on `PATH` is needed for Defold indexing. These are binary selection rules, not a list of systems that passed a GUI test. See the [upgrade test report](docs/upgrade-test.md) for tested configurations.

## Select the project's engine API

Open the game directory, a subdirectory such as `scripts/`, or a parent containing one game. The helper checks the worktree and its nearest ancestors before looking for a single nested `game.project`. If the search is ambiguous or incomplete, it starts plain LuaLS and logs why. Open each game as a separate worktree in that case. The helper does not launch Defold or write to the game project.

Usually no settings are needed. To choose an engine, run `zed: open project settings` and merge the example into the **opened worktree's** `.zed/settings.json`. For a default across projects, use Zed's user settings instead.

```json
{
  "lsp": {
    "lua-language-server": {
      "initialization_options": {
        "defold": { "editorPath": "/Applications/Defold.app" }
      }
    }
  }
}
```

On macOS, point `editorPath` to the `.app` bundle. On Windows or Linux, use the executable, for example `C:/Tools/Defold/Defold.exe` or `/opt/Defold/Defold`. Relative `editorPath` and `apiPath` values resolve from the **detected game directory**, not necessarily the worktree root.

The helper uses these settings in order:

1. `"apiPath": "tools/engine-api"` uses a local directory containing `.lua` annotations. No engine API download is needed.
2. `"version": "1.14.1"` pins a release. A full engine SHA pins a build. `"version": "stable"` explicitly selects the official stable channel and skips editor detection.
3. Otherwise, `editorPath` selects the editor. Without an explicit path, the helper checks registered installations, standard locations, and `PATH`. If it finds different engine builds, select one explicitly. If it finds none, it logs a warning and uses stable.

Remove any higher-priority override (including one in user settings) before selecting a lower-priority source. An invalid selected path or version is reported rather than silently replaced. Restart the language server after changing engine settings. Downloads use Defold's official `ref-doc.zip`; older releases can provide fewer type details. Matching cached APIs work offline.

### Project libraries and highlighting

Run **Project → Fetch Libraries** in Defold. The helper follows dependencies in `game.project`, including transitive dependencies, and reads exported folders from matching ZIPs in `.internal/lib`. It gives LuaLS the Lua modules and annotations generated from local and exported `.script_api` files. It checks for changes every four seconds; obsolete cached ZIPs are not indexed. Binary-only libraries cannot provide signatures by themselves. Supply a `.script_api` or LuaLS annotations for those symbols.

Tree-sitter highlights Lua syntax. To add semantic highlighting for symbols LuaLS recognizes, merge `"languages": { "Defold": { "semantic_tokens": "combined" } }` into Zed settings. If `.lua` files open as another language, select **Defold** in the language picker or add `"file_types": { "Defold": ["*.lua"] }` to project settings.

## Upgrading from 0.1.4 to 0.2.0

1. Update using the appropriate [installation method](#installation). Keep the profile, cache, and project settings. Open the project and confirm Zed's trust prompt only if you trust the folder.
2. Most users need no settings changes. If you have multiple engine builds, [select the project's editor](#select-the-projects-engine-api). Allow network access for missing binaries and the first official API download. The extension can reuse a matching 0.1.4 LuaLS binary but does not treat the old third-party annotations as a version match.
3. Open a `.script` file and type `go.`. Look for `get_position` and its documentation. If engine completion works but library functions are missing, fetch the libraries in Defold and wait a few seconds. No restart is needed after a fetch. Check the Defold language server log in Zed for library and engine selection errors.

**Existing settings:**

- Keep `lsp.lua-language-server` and `languages.Defold.language_servers`. Neither public ID changed. If you tried the `defold-luals` prototype, use `lua-language-server` instead.
- Hint, completion, and diagnostic defaults are preserved, including `include` as an alias for `require`. Explicit LuaLS settings take precedence over defaults. User library paths from Zed and the worktree's `.luarc.json` or `.luarc.jsonc` are retained alongside engine and project libraries.
- `binary.arguments` and `binary.env` still reach LuaLS. An explicit `binary.path` bypasses the extension's launcher. To retain Defold indexing with a custom LuaLS, remove that setting and put `lua-language-server` on `PATH`. A custom `--configpath` argument can supersede the generated configuration. The upgrade does not rewrite game files or editor settings.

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

## Developer checks and release order

From the repository root, with the development prerequisites installed:

```sh
cargo test --locked -p zed-defold
cargo test --locked -p defold-zed-helper
cargo build --locked --release --target wasm32-wasip1 -p zed-defold
```

For the real LSP tests, set `LUALS_BIN` to the absolute path of a LuaLS executable. Run `cargo test --locked -p defold-zed-helper --test lsp -- --include-ignored`. Set `DEFOLD_VERSION=1.14.1` to exercise official release downloads instead of the local test API.

Before starting this sequence, resolve the [registry release checklist's filesystem-access review item](docs/registry-release.md). The maintainer must submit the registry update and communicate with reviewers personally, in accordance with Zed's AI policy.

Before tagging a catalog candidate, resolve the native helper's access outside the worktree with Zed or change the implementation. Follow the [registry release checklist](docs/registry-release.md) as well as these build checks.

1. Verify the same version in `extension.toml`, `Cargo.toml`, and `native/Cargo.toml`. Check `Cargo.lock` with the locked builds above. Review `CHANGELOG.md` against the proposed release.
2. Test an upgrade from 0.1.4 in an isolated Zed profile without deleting the cache. Record the install method, versions, and results; see the [smoke test and its limitations](docs/upgrade-test.md).
3. When ready to release, tag the tested commit with `v` plus the manifest version (for example `v0.2.0`) and push the tag. The [release workflow](.github/workflows/native.yml) requires the native matrix and WASM job to pass. It checks the versions and all six helper assets before creating the GitHub release.
4. Inspect the assets with `gh release view v0.2.0 --json assets` (substitute the actual tag). In a fresh profile with an empty extension cache and no helper on `PATH`, test the tagged extension. Verify the helper download and `go.get_position` completion, not just that LuaLS starts.
5. Only after that check, submit the matching commit and version to the [Zed extension catalog](https://github.com/zed-industries/extensions). A GitHub release alone does not update the catalog. Verify catalog installation and upgrade separately when the version is available.

## License

[Apache-2.0](LICENSE)
