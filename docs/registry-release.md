# Registry release checklist: 0.2.0

The extension starts LuaLS directly. A GitHub release may provide optional prepare CLI binaries for manual use. They are not required release assets for a catalog install: Zed neither downloads nor runs the CLI.

## Access to review

- Open the game root. The WASM extension reads `game.project` and `.defold-zed/prepared.json` via `Worktree::read_text_file`. It does not search for games above or below the worktree or discover local editor installations or API paths.
- The default official stable API and APIs pinned by release version or engine SHA are cached in the extension work directory. No prepare step is needed for engine completion.
- A valid schema-1 marker enables the fixed project library directory. The marker contains an engine flag, not configurable paths. If true, it selects the fixed prepared engine directory instead of the default API. An explicit Zed version or SHA takes priority.
- Only the user invokes the optional native CLI to create the prepared files. Watch mode is also an explicit CLI choice, not a background process launched by the extension.

## Before submission

1. Review Zed's [publishing prerequisites](https://zed.dev/docs/extensions/publishing/prerequisites), [contribution rules](https://github.com/zed-industries/extensions/blob/main/CONTRIBUTING.md), and [AI policy](https://github.com/zed-industries/extensions/blob/main/AI_POLICY.md). The human maintainer must understand the changes and write the registry PR description and review replies in their own words.
2. Test the exact candidate in a fresh profile without a helper, then upgrade a 0.1.4 profile without clearing its settings or cache. Check the server ID, user library paths, engine completions with stable and pinned APIs, and completions after manual preparation and a language server restart. Record the platform, candidate commit, installation method, and any untested cases. See the [direct server verification](direct-server-test.md) for completed tests and limitations. The [historical wrapper test](upgrade-test.md) is not evidence for this design.
3. Follow [Updating an Extension](https://zed.dev/docs/extensions/publishing/updating-and-maintenance). Update only the `extensions/defold` submodule and its version in `extensions.toml`. Keep the existing HTTPS URL. The commit must be on a public branch and the version must match its `extension.toml`.
4. After the registry PR merges, verify the version served by the registry before announcing the update. Publishing on GitHub alone does not update the catalog.
