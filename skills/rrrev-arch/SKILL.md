---
name: rrrev-arch
description: >
  Write or update a project's `.rrrev/arch.toml`, the layer map rrrev's architecture view (`ga`
  or `:arch` in rrrev) draws reviews on. Use this skill whenever the user asks to set up, write,
  fix or extend the rrrev architecture config or layers, says the architecture view is empty,
  wrong or missing modules, or asks to "make rrrev understand this project's layers", even if
  they only say "set up arch for rrrev" or "add the new project to the arch config".
---

# rrrev architecture config

rrrev's architecture view shows a review as a diagram: one horizontal band per layer of the
project, top to bottom, with every module (file) as a box and the selected module's uses drawn
as lines. It needs `.rrrev/arch.toml` at the repository's root to know the layers. Your job is
to write that file so the diagram matches how the project is actually built, and to check it
with `rrrev arch check` before you hand it back.

## 1. Learn the project's layers

Look for what the project already says about its structure before you invent anything:

- Build files that split the code: `.fsproj`/`.csproj` project references, Cargo workspaces,
  `package.json` workspaces, Go modules, Python packages.
- Architecture docs, ADRs, `AGENTS.md`/`CLAUDE.md`/`README` sections on layers or boundaries.
- Scripts or lint rules that enforce boundaries (e.g. a `check-architecture.sh`, dependency-cruiser,
  ArchUnit, import-linter). These are the best source for `may_use`.
- The folder tree itself (`git ls-files | sed 's|/[^/]*$||' | sort | uniq -c`).

A layer is a group of modules at the same level of the dependency flow: entry points (HTTP
handlers, CLI, UI pages), application services, domain logic, domain types, data access and so
on. Aim for 3 to 7 layers. Too many makes thin bands; one giant layer tells the reviewer nothing.
Tests, scripts, generated code and vendored code usually stay out.

If the repository holds several apps that don't import each other (a backend and a frontend, a
CLI and a web app, services in a monorepo), give each one its own **view** (see below) rather
than putting all their layers in one stack. Their layers don't relate, and imports never cross
between them. In rrrev, `:arch` opens on the view the review changes most and `Tab` switches
between views.

## 2. Decide the order with the user

`position` sets where each layer is drawn: `1` at the top, then down. The usual choice is the
entry point at the top and the data or core types at the bottom, so uses point down. Some
people prefer it the other way. If the user hasn't said, use entry point at the top, and say
so in your answer so they can flip it.

## 3. Write `.rrrev/arch.toml`

```toml
# Files no layer should take, even when a layer's paths match them.
exclude = ["**/obj/**", "**/bin/**", "**/*.generated.*"]

# For JavaScript/TypeScript only: import prefixes and the folder each one
# stands for, as in tsconfig `paths` or a bundler alias.
[aliases]
"@/" = "client/src/"

[[layer]]
name = "Entry points"
position = 1
description = "HTTP routes and the CLI"
paths = ["server/src/App.Api/**/*.fs", "server/src/App.Cli/**/*.fs"]

[[layer]]
name = "Services"
position = 2
paths = ["server/src/App.Services/**/*.fs"]
may_use = ["Domain", "Domain types"]

[[layer]]
name = "Domain"
position = 3
paths = ["server/src/App.Domain/**/*.fs"]
may_use = ["Domain types"]

[[layer]]
name = "Domain types"
position = 4
paths = ["server/src/App.Domain.Types/**/*.fs"]
may_use = []
```

Rules of the format:

- Top-level keys (`exclude`, `[aliases]`) go before the first `[[layer]]` or `[[view]]`: that's TOML.
- Every layer needs a unique `name`, a unique integer `position` and at least one glob in `paths`.
- Globs are relative to the repository root: `*` matches within one folder, `**` across folders,
  `?` one character. No braces.
- Match source files, not whole folders: `server/src/App.Api/**/*.fs` rather than
  `server/src/App.Api/**`. Otherwise project files, migrations and assets show up as boxes.
  Give a layer one glob per extension when it mixes languages.
- Each module is labelled by its path under the fixed start of the glob that matched it
  (`Http/Endpoints` for `server/src/App.Api/Http/Endpoints.fs`), so globs rooted at each
  project's folder give the shortest names.
- A file that two layers match goes to the one written first in the file, so put the specific
  layer before a broad one (`src/core/**` before `src/**`).
- `may_use` is optional. Leave it out and the layer may use anything. Give it and any use of a
  layer not listed shows as a violation in the review. A layer may always use itself. Only add
  `may_use` for rules the project actually holds (a check script, an ADR, project references),
  not for ones you'd like it to hold.
- `description` is optional and only for people reading the file.

rrrev finds uses between modules by reading each file, without building the project:

- Rust, JavaScript/TypeScript, Python: by their imports.
- F#, C#, Java and Kotlin (read together), Go: by the names they use, looked up through
  namespaces, packages and imports.
- Swift: by type names, as files of a target don't import each other.
- Ruby: by constants, and `require` when it names a file of the project.
- C and C++: by `#include`. A header and its source file are separate modules, and users point
  at the header, so put both in the same layer.
- Lua: by `require`, `dofile`, `loadfile` and Playdate's `import`, when the name is written out.

Files in other languages still show as boxes but without lines.

### Several apps: views

Put each app's layers in a `[[view]]` with a `name`, as `[[view.layer]]` tables. Each
`[[view.layer]]` belongs to the `[[view]]` above it. A config has either top-level `[[layer]]`s
or `[[view]]`s, never both. The top-level `exclude` and `[aliases]` apply to every view, and
a view can add its own `exclude`. Positions and `may_use` names only count within their view.

```toml
exclude = ["**/obj/**", "**/*.test.ts", "**/*.test.tsx"]

[aliases]
"@/" = "client/src/"

[[view]]
name = "server"

[[view.layer]]
name = "Entry points"
position = 1
paths = ["server/src/App.Api/**/*.fs"]

[[view.layer]]
name = "Domain"
position = 2
paths = ["server/src/App.Domain/**/*.fs"]
may_use = []

[[view]]
name = "client"

[[view.layer]]
name = "Pages"
position = 1
paths = ["client/src/modules/*/pages/**/*.tsx"]

[[view.layer]]
name = "Shared"
position = 2
paths = ["client/src/components/**/*.tsx", "client/src/components/**/*.ts"]
```

Keep view names short and lowercase (`server`, `client`, `cli`): they show as tabs in rrrev and
people type them in `:arch <view>`.

## 4. Check it and iterate

Run `rrrev arch check` from the repository root. It reads the working tree with your config and
prints:

- for each view, each layer with its module count, a sample of names, and which other layers it uses;
- the uses that break `may_use`;
- modules with no uses either way;
- code in no layer (of any view), by folder, leaving out what `exclude` drops;
- files in a language rrrev doesn't read imports from.

Fix the config until:

- every layer has modules, and none is a catch-all of unrelated code;
- "code in no layer" holds only tests, scripts, tooling or generated code;
- each `may_use` violation is a real one, not a wrong glob. If the project's own check passes
  but rrrev reports a violation, the layer's paths are probably wrong;
- the "uses" lines mostly point one way down the positions. Lots of upward uses usually means
  two layers are swapped or one layer is really two.

## 5. Hand it back

Tell the user the layers you chose and why, the order they're drawn in, any `may_use` rules and
where they come from, and anything `rrrev arch check` still reports that they should look at.
Don't commit the file unless they ask.
