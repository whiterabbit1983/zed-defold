# Registry release checklist

Defold is already in the Zed registry. Publishing an update is separate from publishing helper binaries on GitHub. Do not tag a registry candidate until the scope of filesystem access is settled.

## Open review item for 0.2.0

The native helper is the launch wrapper for LuaLS, not LuaLS itself. The current default behavior includes these reads:

- To select an engine, it checks Defold installation records in the user's home directory, standard installation locations, and editor build metadata. An explicit `editorPath` or `apiPath` can also point outside the worktree.
- To support opening only a game's `scripts/` folder, it checks ancestors for `game.project`. It can then index sibling source files and `.internal/lib` archives outside the folder opened in Zed.
- The generated index and engine cache are written in the extension's work directory. This does not resolve the question about reads outside the worktree.

The [publishing prerequisites](https://zed.dev/docs/extensions/publishing/prerequisites) restrict out-of-environment access and workarounds for extension API limitations. They also apply to updates. Before submitting this design, the maintainer must obtain guidance from Zed or change the implementation. A passing build or an explicit path setting is not an exemption. Zed points policy questions to [its Discussions forum](https://github.com/zed-industries/zed/discussions) in the [publishing FAQ](https://zed.dev/docs/extensions/publishing/faq#policy-discussion).

## Once this is resolved

1. Review the [contribution rules](https://github.com/zed-industries/extensions/blob/main/CONTRIBUTING.md) and [AI policy](https://github.com/zed-industries/extensions/blob/main/AI_POLICY.md). The human maintainer must understand the changes and write the registry PR description and review replies in their own words. Do not automate the submission or post AI-generated comments to maintainers.
2. Test the exact candidate commit in Zed. Upgrade an existing 0.1.4 profile without deleting its settings or cache. Check the `lua-language-server` ID, user library paths, engine completions, and adding and removing a project dependency. Record the platform and any setup not exercised by the test. See [the upgrade report](upgrade-test.md).
3. If the approved design still downloads a helper, publish the matching versioned GitHub binaries first. Check that all expected release assets are public. Test a fresh installation with no helper on PATH and no helper or API cache; a dev install alone does not test the download path.
4. Follow [Updating an Extension](https://zed.dev/docs/extensions/publishing/updating-and-maintenance): update **only** the `extensions/defold` submodule and its version in `extensions.toml`, keep the existing HTTPS URL, and submit the update for human review. The submodule commit must be on a public branch and the version must match `extension.toml` at that commit.
5. After the registry PR merges, verify the version served by the registry before announcing the catalog update.
