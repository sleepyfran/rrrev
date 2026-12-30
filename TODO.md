# TODO

## Next up

- [x] `?` help overlay listing every keybinding and `:` command.
- [x] `/` search across the whole diff, with `n` / `N` for next and previous match.
- [x] `*` searches for the word under the cursor and highlights it without moving the cursor or scrolling; `n` / `N` go from there.
- [x] `<space><space>` finds a file: the review's files rank higher and the rest of the repository follows, kept to the folders of a `.grep-scope` at the root (or the main checkout's, from a worktree). Enter opens a changed file in the diff and any other in the file view; `C-o` comes back.
- [ ] The file finder has no preview, and a file opened from it is read from disk, so in a review of other commits it shows the working tree's version.
- [ ] No way to ignore `.grep-scope` from the file finder for a one-off search of the whole repository.
- [x] Stop the `claude` process when quitting during a walkthrough or a question.
- [x] Drop `:organize`, its plan view (`gp`) and its inline agent notes: `.rrrev/arch.toml` and `L` order the review now.
- [x] `:walkthrough` opens a picker: a saved walkthrough, or a new one of everything, of the stack layer under the cursor (`:walkthrough all` / `layer`), or of a part you describe (`:walkthrough about <what>`). One is kept per scope and dropped once its hunks change.
- [x] Walkthrough steps show what the AI asks for, one piece under the other: hunks, lines of any file at either end (changed or not), and illustrative snippets, each with a caption and lines to highlight. Steps follow the layers of `.rrrev/arch.toml` when there is one, with a rail showing where each step sits.
- [ ] A walkthrough of a part you describe always looks at the whole change; in a stack it can't be limited to one layer.
- [x] `rrrev tour [what]`: a tour of the project as it is, with no change behind it, written by Claude. The tour menu is home: the big picture (the map of its parts, where it starts, the core ideas, where things go, house rules), journeys the tours suggest next (`Follow: …`), `Follow something else…` (`:tour about <what>`), and the map (`:arch`) when there's a `.rrrev/arch.toml`. It needs the `claude` CLI and says so when it's missing.
- [x] Tours keep how far you got (`read 4 of 9`) and say when their code has changed since they were written. `Enter` on a slide opens its file in Neovim at the lines it points at.
- [x] `:tour share` writes the tour open into `.rrrev/tours/<name>.json` to commit; `rrrev tour` lists the team's tours, and picking one makes it yours so your place is kept.
- [ ] A tour inside a review: `:tour <layer>` or "explain this part of the project" before reviewing a change in code you don't know.
- [ ] Comments made during a tour, exported with `Y` as questions for the team or an agent; today the deck has no comments or `a`.
- [ ] Tours read files only as they are on disk; a tour of another branch or commit isn't possible yet.
- [ ] A shared tour that was picked stays your copy: later changes the team commits to it don't come through until you `:tour clear`.
- [ ] Walkthrough file pieces are highlighted on their own, out of the file's context, so a piece that starts inside a comment or string can colour wrongly.

## From the native-review-tool demos

- [x] Word-level highlights of what changed inside a changed line.
- [x] Breadcrumbs: the definitions around the cursor, and on each hunk header.
- [x] Read past a hunk: `[e` / `]e` for 20 more lines, `ze` for the whole function.
- [x] Ask the AI about a line, selection or hunk, in a side panel (`a`).
- [x] What you went through (good / read on screen / not seen) and a verdict (`S`).
- [x] Copy every comment for an agent (`Y`); copy lines (`y`).
- [x] A real parser (tree-sitter) for the scopes: Rust, Python, JS, TS/TSX, Go, Java, C, C++, C#, Ruby, Swift, Kotlin, Lua and F#, once enabled with `rrrev lang enable`; other files still go by indentation.
- [x] Load tree-sitter grammars at runtime: `rrrev lang enable <name>` fetches a grammar at the commit `languages.toml` pins and builds it into `~/.local/share/rrrev/grammars`; `rrrev lang list` shows what's enabled and whether each LSP server is in Mason. Scope rules live in `src/languages/queries/<lang>/scopes.scm`.
- [x] The `gh` box renders the server's markdown with its code highlighted and set apart from the docs, and the name of the file the symbol is declared in as its title.
- [x] Offer to build a language's grammar in the app, the first time the cursor reaches one of its files; it builds in the background and colours and breadcrumbs follow without a restart.
- [x] Fold plumbing: hunks that only change imports or exports (`plumbing.scm` per language) start folded, files that are all plumbing (lockfiles too) fold whole with a badge, and both count as done.
- [x] Fold plumbing lines inside a hunk that also changes code, to one `▸ plumbing` row each run.
- [ ] A structural diff with tree-sitter; today changes come from a word-level diff.
- [ ] Show the commit messages of the range (the "description").
- [x] `gl` / `:commits` lists the review's commits in the sidebar, newest first, by layer in a stack, with "Uncommitted" on top when there are changes on what's checked out, each with its age (like `3d`), files and `+` / `-`; the one picked shows on the right under its message. `]l` / `[l` move between commits from the diff, `gf` lists the commit's files, and `q` or `gl` goes back to the review where it was left. `rrrev commits` starts there, and `q` quits. Nothing is marked or saved on a commit. Works for `rrrev stack`, `rrrev jj` and every other way to start a review.
- [ ] The `gl` list is read when it opens: a commit or edit made meanwhile shows only after leaving and pressing `gl` again.
- [ ] A commit's page in `gl` leaves out files with no hunks (binary, renamed without changes), as a stack layer's does; `gf` lists them.
- [ ] `L` doesn't group a commit's files by layer while looking at commits (`gl`).
- [x] GitHub mode, the basics: `rrrev pr [number|url|branch]` (or a picker of the open ones) fetches a PR and checks it out in its own worktree (`.git/rrrev/worktrees/pr-N`) for the LSPs; `p` on the verdict page posts the verdict and comments as one review.
- [x] In a stack, `ga` / `:arch` shows the layer the cursor is in; `:arch all` shows the whole stack and `:arch layer` goes back.
- [x] `L` groups the files list under the layers of `.rrrev/arch.toml`, top layer first, without opening `:arch`; off by default and only offered when the file exists. `]f` / `[f` and `]u` / `[u` follow the grouped order.
- [x] In a stack, `L` splits each stack layer into the layers of `.rrrev/arch.toml` its files are in, as groups under it in the stack view, and `L` again puts it back whole. From `gf` it goes back to the stack split.
- [x] `ga` / `:arch` draws uses between Swift files, by the types they name, and lists the functions, initializers and computed properties the review changes.
- [ ] In `:arch`, Swift files that only call another file's free functions, or members an extension adds to a system type, show no use between them.
- [x] `ga` / `:arch` draws uses, and lists the functions the review changes, for C, C++, C#, Go, Java, Kotlin, Lua and Ruby too.
- [ ] In `:arch`, a method called on a value whose type isn't written down (`x := store.New(); x.Save()`) shows no use, in Go, Java and Kotlin.
- [ ] In `:arch`, a C or C++ function changed only in its source file shows no callers, as they include the header. Include folders set by the build aren't read either.
- [ ] In `:arch`, Java's `getTitle()` and Kotlin's `title` aren't matched as the same thing when listing callers.
- [ ] In `:arch`, C# project references and `<Using Include>` in `.csproj` files aren't read, so a type two other projects both declare shows no use.
- [ ] In `:arch`, `Gemfile` and `Rakefile` aren't read, and Rails associations (`has_many :posts`) show no use.
- [ ] In `:arch`, Lua modules whose name is put together at run time (`require("a." .. name)`) show no use.
- [ ] The files list by layer reads `.rrrev/arch.toml` once at start, so edits to it need a restart.
- [x] With `L` on, each layer's files follow the order the change runs in: an entry point (changed code only unchanged code calls) marked ▶, then what it calls, depth first. A call is a file naming a function the review adds or changes in another, so a type-only import or a use of untouched helpers doesn't count, and files that only re-export are looked through. A file the review only takes lines out of is never an entry point.
- [x] With `L` on, each layer is a tree: a file nothing in that layer leads to (an entry point, or one called from another layer) at the top, and the files it leads to within the layer under it with `├` / `└`.
- [ ] The trees are one level deep, so it isn't always clear which child calls which.
- [x] In a stack, `L` puts the files of each group in the same order as the files list (an entry point first, then what it calls), without the ▶ or the tree. Each stack layer is read when the cursor first gets to it, so its order shows a moment after.
- [ ] `:arch` doesn't mark entry points yet.
- [ ] Hand-offs the imports can't see (router state, events, DI) don't link entry points; an `entry = [...]` hint in `.rrrev/arch.toml` could cover them.
- [ ] Ask the language server to confirm an entry point's caller; today calls are found by name.
- [x] `gd`, `gr` and `K` in Swift: `sourcekit-lsp` isn't in Mason, so it's found on `PATH`, where Xcode or a Swift toolchain puts it.
- [ ] Swift in an Xcode project (no `Package.swift`) needs a `buildServer.json` from `xcode-build-server config`; `:lsp` doesn't say so when it's missing, and `rrrev pr` worktrees don't get a copy when git ignores it.
- [ ] GitHub mode, the rest: the PR queue, CI checks, existing review threads, merging, and picking up new pushes without restarting.

## Polish

- [x] Syntax highlighting for diff lines (tree-sitter `highlights.scm`).
- [ ] Side-by-side diff view, falling back to unified in narrow panes.
- [ ] Keybindings configurable from a TOML file.
- [ ] Files sidebar as a collapsible directory tree instead of a flat list.

## Known gaps

- [ ] Files with no hunks (binary, empty, mode-only changes) can't be marked as reviewed and don't count toward progress. Needs a file-level id.
- [ ] Comments are anchored by hunk id plus line indices within the hunk. If only the hunk's context lines change, the id stays the same but the indices can shift, so a comment can show under a neighboring line.
- [ ] Comments on a file that has left the diff aren't shown anywhere in the UI (they're still saved and exported).
- [x] `:comments` list of every comment, to jump to or delete from.
- [ ] `]u` searches after the cursor, so when the cursor already sits on an unreviewed stop, the first `]u` moves past it.

- [x] `rrrev pr --cleanup` removes the worktrees earlier `rrrev pr` runs left in `.git/rrrev/worktrees`, keeping any with changes of your own. The PR refs it fetched (`refs/rrrev/pr/N`) stay.
- [ ] Offer to remove a PR's worktree once it is merged or closed, so `rrrev pr --cleanup` isn't needed by hand.

- [x] Inside Rex, `Enter` in the file view opens Neovim in a floating window over rrrev instead of taking over the pane.

## Deferred on purpose

- [ ] Have the app hand comments to an AI agent itself (a new `CommentSink` in `src/export.rs`). Left out so the harness and session stay yours: `Y` copies a brief to paste into one, and `rrrev --export md | claude -p "apply these review comments"` pipes them.
- [x] jj stacks (`rrrev jj`), read through git in a colocated workspace.
- [x] In `rrrev stack`, what isn't committed yet is a group of its own ("Not committed yet") on top of the checked-out layer, instead of being mixed into that layer.
- [x] In a stack, a hunk whose added lines a layer above rewrites, takes out or puts new lines between says `↑ changed later in …` on its header, and each rewritten line gets a `↑` in the gutter. `gu` goes to that change (again to go further up) and `C-o` comes back. Works for `rrrev stack` and `rrrev jj`.
- [x] A comment on lines a layer above changes shows `(maybe addressed in …)`, in the diff and in `:comments`, and `Y` and `--export` say so too.
- [ ] `:comments` can't hide the comments marked maybe addressed.
- [ ] A layer that needs a rebase doesn't start where the one below ends, so lines aren't followed past it and nothing below it gets a `↑`.
- [ ] When several layers above change the same hunk, `gu` from its header goes to the nearest one only. The others are reached with `gu` on the lines they change, but new lines put in between by a layer that isn't the nearest can't be reached.
- [ ] jj workspaces that aren't colocated (the ones `jj workspace add` makes): no `.git` to read through.
- [x] `I` for a jj stack: the change sets made to each layer since rrrev first saw it, from the evolog; `:reset-original` to start over.
- [x] `I` lists the latest change set first, each titled with when it was made; `o` switches to layer by layer. `O` asks before it starts over from the stack as it is.
- [ ] In the `I` view, `:arch` can't draw one change set on its own, so it shows the whole stack.
- [ ] Comments made in the `I` view anchor to its hunks, so the stack view doesn't show them (they still export).
- [ ] Compare with any jj operation (`:since <op>`), e.g. the one an agent reports.
- [ ] More diff sources behind `DiffSource` (`src/diff/mod.rs`): a diff piped in on stdin (needs keys read from `/dev/tty`).
