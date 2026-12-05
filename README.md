# Zed Defold Extension

A Defold game engine extension for the Zed editor that provides Lua language support for Defold script files.

## 🚀 Installation

### Using Zed's Built-in Extension Installer (Recommended)

The easiest way to install this extension is to use Zed's "Install Dev Extension" feature, which handles compilation automatically:

1. **Clone this repository**:
```bash
git clone https://github.com/whiterabbit1983/zed-defold.git
cd zed-defold
cargo install --locked --path native
```

   Ensure Cargo’s binary directory (`~/.cargo/bin` by default) is on the PATH visible to Zed. Restart Zed after installation. Reinstall the helper with `--force` after editing it.

2. **Open Zed and install the dev extension**:
   - Press `Ctrl+Shift+P` (Windows/Linux) or `Cmd+Shift+P` (macOS)
   - Type `zed: install dev extension`
   - Select the command and navigate to this extension's directory
   - Zed will automatically compile and install the extension

3. **Done!** The extension will appear in your installed extensions list.

> **Note**: Zed will automatically install the required `wasm32-wasip1` Rust target and compile the extension if needed. You can skip the manual steps below.

### Manual Build and Installation (Advanced)

If you prefer to build manually or Zed's auto-compilation doesn't work:

1. **Install the WebAssembly target** (if not already installed):
```bash
rustup target add wasm32-wasip1
```

2. **Build the extension**:
```bash
cargo install --locked --path native
cargo build --locked --release --target wasm32-wasip1
```

This creates `target/wasm32-wasip1/release/zed_defold.wasm`

3. **Install using Zed**:
   - Press `Ctrl+Shift+P` (Windows/Linux) or `Cmd+Shift+P` (macOS)
   - Type `zed: install dev extension`
   - Navigate to this extension's directory
   - Zed will register the pre-built extension

### Prerequisites

- [Rust](https://rustup.rs/) (latest stable version) - for manual builds
- Zed editor installed

## Engine and project API support

Open the game, one of its subfolders (such as `scripts/`), or a parent folder containing one game. The extension first checks the worktree and its nearest ancestors, then looks for a single nested `game.project`. If the search is ambiguous or incomplete, it starts plain LuaLS and logs why. Open each game as a separate worktree in that case. The extension runs a native Rust helper alongside LuaLS to read editor metadata and project ZIPs outside the WASM sandbox. It needs no Python installation. The extension looks for `defold-zed-helper` on PATH first, then in its versioned cache. With a published release, it can download the matching binary from this extension’s GitHub release. For an unreleased checkout, build the helper with the dev installation command above. It does not launch Defold or write to the game project. LuaLS comes from PATH, or the extension downloads LuaLS 3.19.2 on supported platforms.

Normally no settings are needed: the extension checks registered installations, standard locations and PATH. If several different engine builds are found, specify one. If none are found, it uses the official stable channel and logs a warning. For a machine-wide default, use Zed's user settings. For a project override, put this in the opened Zed worktree’s **`.zed/settings.json`**. Zed chooses the settings; the helper resolves relative `apiPath` and `editorPath` from the detected game directory:

```json
{
  "lsp": {
    "lua-language-server": {
      "initialization_options": {
        "defold": { "version": "1.14.1" }
      }
    }
  },
  "languages": { "Defold": { "semantic_tokens": "combined" } }
}
```

Instead of `version`, use `"editorPath": "/Applications/Defold.app"` (or the executable on Windows/Linux), or `"apiPath": "tools/engine-api"` for a directory of local Lua annotations. Precedence: local API directory → explicit version/SHA → editor metadata → stable. Omit the user-level version if you want to override it with a project editor path. A configured but invalid path/version is reported, not silently replaced. Use `"version": "stable"` to explicitly track stable. Restart the language server after changing engine settings. The first download needs internet; cached versions work offline. The source is Defold's official `ref-doc.zip` (older releases can provide fewer type details).

**Project libraries:** run **Project → Fetch Libraries** in Defold. The indexer follows the dependencies in `game.project` and reads exported folders from matching ZIPs in `.internal/lib`. It feeds Lua modules and generated annotations from local and exported `.script_api` files to LuaLS. Changes are checked every four seconds; obsolete cached ZIPs are not indexed. Binary-only libraries cannot provide signatures: add the library's `.script_api` or a LuaLS annotation file to your project. Tree-sitter colors Lua syntax; the optional `combined` setting adds semantic highlighting for symbols LuaLS recognizes.

Check the Defold language server log in Zed for missing libraries or engine selection errors. If ordinary `.lua` files open as another language, select **Defold** in Zed's language picker or set `"file_types": { "Defold": ["*.lua"] }` for this project.

## Upgrading from 0.1.4 to 0.2.0

**Most users do not need to change any settings.** After updating from the Zed extension catalog, open your Defold project as usual. If Zed asks whether you trust the folder, confirm only if you trust the project. Allow internet access on the first run so the extension can download its native helper and the official Defold API. Catalog installs do not require Rust or Python. If you are testing an unreleased checkout instead, follow the dev installation steps above.

**If you have more than one Defold installation**, tell the extension which editor this project uses. Open the command palette and select `zed: open project settings`. Merge this example into `.zed/settings.json`, keeping your other settings:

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

On macOS, point to the `.app` bundle itself. On Windows or Linux, point to the executable, for example `C:/Tools/Defold/Defold.exe` or `/opt/Defold/Defold`. To use the same installation across projects, set `editorPath` in your Zed user settings instead. Remove any `version` or `apiPath` override if you want the editor installation to determine the API. Save the settings and restart the language server from the command palette.

**Verify the update:** open a `.script` file and type `go.`. The completion list should include `get_position`. If engine completions work but a library's functions are missing, run **Project → Fetch Libraries** in Defold and wait a few seconds. No restart is needed after fetching libraries.

**Compatibility with existing settings:**

- Keep your `lsp.lua-language-server` settings and `languages.Defold.language_servers` list. No migration is needed for either public ID. If you tried the unpublished `defold-luals` prototype, switch its key back to `lua-language-server`.
- Existing hint, completion and diagnostic defaults are preserved, including `include` as an alias of `require`. Explicit LuaLS settings take precedence. User library paths from Zed and `.luarc.json`/`.luarc.jsonc` are kept alongside the engine and project libraries.
- `binary.arguments` and `binary.env` still reach LuaLS. An explicit `binary.path` tells Zed to launch that executable **instead of the extension**: remove it and put the custom `lua-language-server` on PATH to use automatic Defold indexing. A custom LuaLS `--configpath` can also supersede the generated configuration.
- On the first update allow network access for the platform helper and the official engine API. Old third-party annotations are not used as a version match. A matching 0.1.4 LuaLS binary can be reused. If the helper is unavailable but LuaLS is installed, Lua editing still works; Defold-specific indexing does not. No game files or editor settings are rewritten.

## Setup for Build Tasks

### Prerequisites

1. **Install Defold**: Download from https://defold.com/download/
2. **Install bob.jar**: Defold's command-line build tool
   - Download from: https://github.com/defold/defold/releases
   - Or use the one from your Defold installation

### Environment Variables

To use build tasks, add these to your shell profile (`~/.bashrc`, `~/.zshrc`, or Windows Environment Variables):

```bash
# Path to bob.jar (required for build tasks)
export BOB_JAR="/path/to/bob.jar"

# Defold credentials (optional, needed for cloud builds)
export DEFOLD_EMAIL="your.email@example.com"
export DEFOLD_AUTH="your_auth_token"

# Android signing (optional, for Android bundles)
export ANDROID_KEYSTORE="/path/to/keystore.keystore"
export ANDROID_KEYSTORE_PASS="your_password"
export ANDROID_KEYSTORE_ALIAS="your_alias"

# iOS signing (optional, for iOS bundles)
export IOS_IDENTITY="iPhone Developer: Your Name"
export IOS_PROVISIONING="/path/to/profile.mobileprovision"
```

### Getting Your Auth Token

1. Open Defold Editor
2. Go to **File** → **Preferences**
3. Copy your authentication token from the **General** tab

### Alternative: Shell Scripts

If you prefer shell scripts over Zed tasks, create these in your project:

**`build.sh` (macOS/Linux):**
```bash
#!/bin/bash
java -jar "$BOB_JAR" \
  --email "$DEFOLD_EMAIL" \
  --auth "$DEFOLD_AUTH" \
  build
```

**`bundle.sh` (macOS/Linux):**
```bash
#!/bin/bash
PLATFORM=${1:-js-web}
java -jar "$BOB_JAR" \
  --email "$DEFOLD_EMAIL" \
  --auth "$DEFOLD_AUTH" \
  --platform "$PLATFORM" \
  --bundle-output build/bundle \
  --variant debug \
  resolve build bundle
```

Make them executable:
```bash
chmod +x build.sh bundle.sh
```

Then run from Zed's terminal:
```bash
./build.sh
./bundle.sh x86_64-win32
```

### Available Platforms

- `js-web` - HTML5
- `x86_64-win32` - Windows 64-bit
- `x86_64-macos` / `arm64-macos` - macOS Intel/Apple Silicon
- `x86_64-linux` - Linux 64-bit
- `arm64-android` / `armv7-android` - Android
- `arm64-ios` / `x86_64-ios` - iOS


## Build Tasks

While Zed extensions don't support custom commands (yet), you can use **Zed's task system** to run Defold build commands:

### Quick Install

Use the installer script from the `scripts/` folder of this repository.

Run from your Defold project root:

**Windows:**
```powershell
# From your Defold project root
path\to\zed-defold\scripts\install-tasks.ps1
```

**Linux/macOS:**
```bash
# From your Defold project root
/path/to/zed-defold/scripts/install-tasks.sh
```

### Manual Setup (All platforms)

1. Copy `defold-tasks.json` from this repository to `.zed/tasks.json` in your Defold project
2. Set up environment variables (see [Environment Variables](#environment-variables) section above)
3. Run tasks via `Ctrl+Shift+P` → "task: spawn"

### Available tasks:
- **Resolve Dependencies** - Download project dependencies
- **Clean Build** - Clean the build folder  
- **Build** - Build the project
- **Bundle** - Bundle for HTML5, Windows, macOS, Linux, Android, iOS

### Build Tasks Troubleshooting

**"Could not find or load main class"**
- Check that `BOB_JAR` environment variable points to a valid bob.jar file
- Download bob.jar from https://github.com/defold/defold/releases

**"Authentication required"**
- Set `DEFOLD_EMAIL` and `DEFOLD_AUTH` environment variables
- Or remove `--email` and `--auth` from task arguments for local builds

**"Keystore not found"**
- Check that keystore paths in environment variables are correct
- Or remove keystore arguments from Android bundle tasks

## Code Snippets

**Note:** Zed extensions do NOT support bundled snippets. Install them separately using the provided script.

### Quick Install Snippets

Use the installer script from the `scripts/` folder of this repository:

**Windows:**
```powershell
path\to\zed-defold\scripts\install-snippets.ps1
```

**Linux/macOS:**
```bash
/path/to/zed-defold/scripts/install-snippets.sh
```

### Manual Installation

If you prefer to install snippets manually:

**Windows:**
```powershell
# Create snippets directory
New-Item -ItemType Directory -Force -Path "$env:APPDATA\Zed\snippets"

# Copy the snippets file
Copy-Item defold-snippets.json "$env:APPDATA\Zed\snippets\defold.json"
```

**macOS:**
```bash
# Create snippets directory
mkdir -p "$HOME/Library/Application Support/Zed/snippets"

# Copy the snippets file
cp defold-snippets.json "$HOME/Library/Application Support/Zed/snippets/defold.json"
```

**Linux:**
```bash
# Create snippets directory
mkdir -p ~/.config/zed/snippets

# Copy the snippets file
cp defold-snippets.json ~/.config/zed/snippets/defold.json
```

After installation, restart Zed or run `zed: reload extensions`.

### Available Snippets

The extension provides 26 code snippets for common Defold patterns:

### Lifecycle Functions
- `init` - Initialize script
- `final` - Finalization logic
- `update` - Frame update
- `fixed_update` - Fixed timestep update
- `on_message` - Message handling
- `on_input` - Input handling
- `on_reload` - Hot-reload handling

### GUI Functions
- `gui_init` - GUI initialization
- `gui_on_message` - GUI message handling
- `gui_on_input` - GUI input handling

### Common Patterns
- `factory_create` - Create object from factory
- `go_animate` - Animate game object
- `msg_post` - Post message
- `go_property` - Define script property
- `timer_delay` - Create timer
- `http_request` - HTTP request
- `acquire_input` - Acquire input focus
- `collision_response` - Handle collision
- `contact_point_response` - Handle contact point
- `module` - Lua module template

### GUI Functions
- `gui_init` - GUI initialization
- `gui_on_message` - GUI message handling
- `gui_on_input` - GUI input handling
- `gui_animate` - Animate GUI node

### Property Annotations
- `property` - Define script property
- `class` - Annotate script class
- `field` - Add field annotation
- `selftype` - Annotate self parameter
- `script_template` - Complete script with properties

### Usage Example

Type `init` and press Tab (or Enter) to insert:
```lua
function init(self)
    -- Initialization logic
end
```

**Snippets** do not require a separate download.

## Developer checks

```sh
cargo test --locked -p defold-zed-helper
cargo build --locked --release --target wasm32-wasip1
```

For the real LSP smoke test, set `LUALS_BIN` to an absolute LuaLS executable and run `cargo test --locked -p defold-zed-helper --test lsp -- --include-ignored`. Set `DEFOLD_VERSION=1.14.1` to exercise official release downloads instead of the local test API. The release workflow builds versioned native binaries for macOS, Linux and Windows on x64 and arm64. Platforms without an upstream LuaLS binary need LuaLS on PATH.

### Release order

1. Test the upgrade from the published 0.1.4 in an isolated Zed profile (see `docs/upgrade-test.md`).
2. Push a version tag matching both manifests, for example `v0.2.0`. Wait for the native CI matrix and WASM build. The release job checks all six helper assets before publishing the GitHub release.
3. Check `gh release view v0.2.0 --json assets` and try a fresh Zed installation **without** a helper on PATH. Only then submit the matching commit to the Zed extension catalog. Creating the GitHub release does not update the catalog.

## Troubleshooting

## License

Apache-2.0

## Contributing

Contributions are welcome! Please feel free to submit issues and pull requests.

