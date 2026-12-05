# Historical wrapper test: Defold 0.1.4 → pre-release 0.2.0

**Historical only.** This report and its reproduction steps apply to the discarded native launch wrapper. They do not test the direct LuaLS launch or manual `prepare` CLI in the new design. Do not use these results as release evidence for the current candidate.

**Result:** On Linux, Zed 1.31.0 ran the 0.2.0 checkout after 0.1.4 in the same profile. The test preserved the cache and replaced the extension package by hand. It did **not** test a catalog update, a release helper download, or a GUI upgrade on macOS or Windows.

## Linux: upgrade in one Zed profile

The test used official Zed 1.31.0 (`d62d34e`) on Ubuntu 24.04 x86_64, with Xvfb `:77 -nolisten tcp` and Mesa 25.2.8 software Vulkan (llvmpipe). Zed ran as a non-root user. The container had no host volumes or published ports.

1. **Baseline.** The official 0.1.4 archive was downloaded from the Zed API inside Linux (SHA-256 `61dd3d931403b10c4dbe85f1019b0cb29b7b43909db88230a76d6a6474f11ebb`). Zed opened `game/test.script` as Defold and started LuaLS 3.19.2 after the project was trusted. Typing `go.` showed only `init` and `self`; the test did not confirm `get_position` in 0.1.4. The library path in the LuaLS log ended in `/defold_api`, but the downloaded files were under `/tmp/defold_api` relative to the same version directory.
2. **Replacement.** With Zed closed, only `extensions/installed/defold` was replaced. The profile, project, and `extensions/work` were kept. This build's CLI has no documented `--install-extension` option; the test did not use the store. The 0.2.0 package used the checkout's WASM (built with `--locked`, then converted with `wasm-tools component new`), manifest, and language files. The prebuilt grammar from the official package matched the same revision, `d7602301`. The Linux helper was built from the checkout and supplied on `PATH`, not downloaded from a release.
3. **Restart.** The Zed index showed Defold 0.2.0. In the final run, a wrapper using `tee` recorded actual stdio traffic between Zed and the helper. The helper received its launch context via `DEFOLD_ZED_LAUNCH`. It started LuaLS from the existing `lua-language-server-3.19.2/bin` directory with both `--configpath=…` and the user's `--loglevel=debug` from `binary.arguments`.
4. **Completions.** LuaLS response 9 to `textDocument/completion` included `get_position(id)`. Zed showed its signature and documentation in the menu. During the same session, a dependency was added to `game.project` with a test ZIP in `.internal/lib`. Response 86 included `live_call_271()`. After the dependency was removed from `game.project` but the ZIP was left in place, response 96 at the same position no longer included that symbol. Neither Zed nor the server restarted between requests.

SHA-256 of the tested binaries:

| Binary | SHA-256 |
| --- | --- |
| WASM component | `db38048edd1c184cefa1f73d4abad0ca3746fe3d4cfb0ea7881152738dca1f7b` |
| Native helper | `fe5d3d14a3e7212fb856ddce30540563b37747b2e81d29d593c64fd3dcae7f1a` |

Local temporary evidence was recorded in `/private/tmp/zed-linux-smoke.881GGU/`: `014-Zed.log`, `014-LuaLS.log`, and `014-dot.png`. Its `last/` subdirectory held `Zed.log`, `index.json`, `launch.log`, `requests`, `responses`, and screenshots. The test container was removed.

## Intel macOS: where the GUI test stopped

- The test used macOS 15.7.9 (24G830), x86_64. Stable Zed 1.31.0 (`d62d34e`) was downloaded from the official site. The DMG was mounted read-only and unmounted after the app was copied to `/private/tmp`. Both `codesign --verify --deep --strict` and `zed --system-specs` passed.
- The 0.1.4 sources were extracted with `git archive HEAD` (`28bb2f80`). The profile used the published archive at `https://api.zed.dev/extensions/defold/0.1.4/download` (SHA-256 `61dd3d931403b10c4dbe85f1019b0cb29b7b43909db88230a76d6a6474f11ebb`). Its manifest, `extension.wasm`, and grammar were extracted to an isolated `data/extensions/installed/defold` directory.
- The copied app binary was started directly with `--user-data-dir` and a temporary `.script` file. Settings were placed in `data/config/settings.json`; `HOME`, `CFFIXED_USER_HOME`, and `TMPDIR` were redirected. The sandbox blocked writes outside the temporary tree, network connections, and access to the user's preferences, keychain, and LaunchServices services.
- Zed wrote a startup line in the temporary profile log. macOS then aborted the process (`SIGABRT`): the system log showed that `_RegisterApplication()` did not receive an ASN from `launchservicesd`. The test did not weaken isolation or register the app copy in the user's session. It therefore did not verify loading 0.1.4 in the editor, replacing it with 0.2.0, carrying state forward, or reopening the project.

## 0.2.0 checks outside the GUI

These commands ran in a separate copy of the worktree with temporary Cargo directories. Outbound network access was blocked during the build and tests.

```sh
cargo build --offline --locked --release --target wasm32-wasip1 -p zed-defold
LUALS_BIN=/absolute/path/to/lua-language-server \
  cargo test --offline --locked -p defold-zed-helper -- \
  --include-ignored --test-threads=1
```

In the tested snapshot, the manifest used `lua-language-server` as the server ID and `Cargo.lock` included `jsonc-parser`. The WASM build and all 27 helper unit tests passed. With real LuaLS 3.19.2 (darwin-x64) and a local test API, `completion_and_live_removal` and `worktree_above_and_below_project_and_user_libraries` also passed. The second test opened directories both above and below the game root. This did not test a release helper download through Zed.

SHA-256 prefixes for the tested snapshot: `097ab6b2667f` (`src/lib.rs`), `c31c4f6bffa2` (`native/src/main.rs`), `3bd01220607e` (`native/tests/lsp.rs`), and `569797927040` (`Cargo.lock`).

## How to repeat the macOS GUI check

1. Use a disposable macOS VM with a graphical session. Install exactly 0.1.4 in Zed. Open a folder containing `game.project` and a `.script` file. Wait for `go.get_position` completion and record whether it appears.
2. Keep the profile and cache. Upgrade to the 0.2.0 build under test. For an unreleased checkout, put the matching locally built helper on `PATH`.
3. Check the version in the extensions list. Restart Zed, reopen the project, and repeat the completion check. Verify that a project library symbol appears when its dependency is added and disappears when removed.
4. Save the Zed log and binary versions for both phases. Record the installation method separately: a local replacement does not verify a catalog update.
