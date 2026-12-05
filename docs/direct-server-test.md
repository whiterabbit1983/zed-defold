# Direct language server verification

A real Zed 1.31.0 instance in an isolated Linux Docker profile launched LuaLS 3.19.2 as a child of `zed-editor`. The preparation CLI was not on PATH or in the extension package. Completion responses were captured from the running processes without a protocol proxy.

| Scenario | Result |
| --- | --- |
| Clean cache, `version: "1.14.1"` | Downloaded LuaLS and 41 official Lua annotation files. `go.` returned `get_position(id)`. |
| Separate clean cache, `stable` | Resolved engine SHA `ee283d4dad9fa451dd6399d83602e1dc25133681`. `go.` returned `get_position(id)`. |
| Manually prepared game library | After the server restarted, its log showed a scan of `.defold-zed/library`. `demo.` returned `hello_from_zed()`. Only the generated files were copied into the test game. |
| 0.1.4 profile, manual package swap | Settings and download cache were kept. The server did not stay running after the initial index rebuild. After reopening Zed, it reused the old LuaLS binary and returned `get_position(id)`. This was not a catalog update. |

Component SHA-256 for the above tests: `662002115e1e0b5307735d341093fa0e41258cfe5c326d7cea118eef7fc86bf1`. This component predates the final change to the LuaLS ignore list for watched project libraries.

The Rust integration suite runs the CLI and LuaLS as separate processes. It checks prepared engine selection, completion and hover from `.script_api`, semantic tokens, and live removal and re-addition of a dependency. A Git ignore rule for `.defold-zed/` can prevent LuaLS from seeing newly created files. See the [usage instructions](../README.md) for the workaround.

Neither a catalog installation of 0.2.0 nor a macOS or Windows Zed GUI upgrade is covered by the Linux results. The [older wrapper test](upgrade-test.md) concerns a different implementation.
