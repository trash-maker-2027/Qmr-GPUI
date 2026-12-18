# Release notes

Add a Markdown file in the same PR for breaking changes, noteworthy new
features, observable behavior changes and bug fixes, or changes to platform
support or system requirements. This applies even if only one backend changes.
Include any nontrivial migration steps in the same fragment as the change.

Minor additions to the public API, like exposing an existing accessor or
adding a convenience method, don't need a note unless they give applications
a noteworthy new capability.

CI, tests, benchmarks, examples, internal refactors, docs and tooling behind
`bench-support` or `test-support` don't need notes.

## Deprecations

When renaming or removing public API, prefer keeping a deprecated alias
for one release so applications can migrate. If preserving compatibility
would change the final API design, make the breaking change instead.
Every deprecation must specify
`#[deprecated(since = "X.Y.Z", note = "use … instead")]`. Use the first
release that ships the deprecation, not the removal version. For unreleased
changes, use the planned next version and verify it at release time.

## Adding an entry

Choose a directory, creating it if needed:

- `breaking/`: changes that can break existing code. Say how to migrate.
- `added/`: noteworthy new APIs and features.
- `changed/`: other changes to existing behavior.
- `fixed/`: bug fixes.

Use one descriptive kebab-case filename per change. For example, put this
paragraph in `release_notes/fixed/windows-wheel-settings.md`:

```markdown
gpui_platform_windows: Apply mouse wheel setting changes without restarting
the app.
```

Start with the primary crate name. Don't add a bullet or PR number. The
release command gets the PR number from the commit that added the file.
Run `./script/release-notes check` and `./script/release-notes preview`
from the repository root with Node.js 22.23.4 or newer. No packages needed.

## Previewing an upgrade between Git commits

If you pin GPUI to a Git revision, run `./script/release-notes preview OLD..NEW`
with your current and target commit SHAs. For example, from the original QMR
GPUI pin to the current fork revision:

```sh
./script/release-notes preview 1c184b4e7f07..HEAD
```

Use commits on the same first-parent history. The preview includes fragments
added after `OLD` through `NEW`, using their text at `NEW` or just before a
release consumed them. It ignores uncommitted changes and prints only the
selected notes and migration steps. Changes predating the fragment system
aren't tracked individually.

## Documenting migrations

Keep simple fixes like renames in the summary. If upgrading takes multiple
steps or changes how an application must behave, link to `#migration` in
the summary and add one `##` heading and the steps in the same file.
Say who needs to act, show the code or configuration before and after, and
explain any remaining behavior differences. For example:

````markdown
gpui: `Settings::load` now returns a `Result`. [Handle invalid
settings](#migration) instead of relying on silent defaults.

## Handle invalid settings

If you load settings at startup, decide whether to continue after an error.
Before, loading invalid data returned the defaults:

```rust
let settings = Settings::load(path);
```

To keep that behavior, explicitly select the defaults on error:

```rust
let settings = Settings::load(path).unwrap_or_default();
```

To report the error instead, propagate it with `?`.
````

The website puts the steps in the [Migration Guide](https://gpui.rs/docs/reference/migrations/)
and links to them from the summary. The filename without `.md` becomes the
public anchor. Don't rename it after merging or reuse an existing migration ID.
The title can change without breaking links.

## Upstream releases

QMR Zed pins this fork by Git revision. Use the preview command above to
inspect changes. Publishing crates and announcing releases are part of the
[upstream GPUI release process](https://github.com/zed-industries/gpui/blob/d515a5c87e7c46db8db2478ec22cfea301f6e549/RELEASING.md),
not part of this fork's workflow.
