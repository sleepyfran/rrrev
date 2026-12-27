# AGENTS.md

rrrev is a keyboard-driven terminal tool for reviewing code: vim-style movement over hunks, lines and files, marking things reviewed, inline comments that export to an AI agent, an AI-ordered review plan (`:organize`), an architecture view (`:arch`), and git, `gh stack`, jj and GitHub PR sources. It's Rust (edition 2024) on ratatui, and it's meant to run in small panes inside terminal multiplexers like Rex.

## Hard rules

- **Never edit `README.md`.** The owner writes it by hand. If a change needs a README update, say so and, if asked, give a short summary they can write from. Don't patch the file.
- **Don't commit, push or merge unless asked.** The owner usually commits the work themselves and then says to carry on.
- **Keep `TODO.md` current.** Tick items you finish and add gaps you find. Write them like the existing ones: plain sentences that name the keys and commands involved.

## Build and check

```sh
cargo build
cargo test          # or `cargo test <filter>`, e.g. `cargo test arch`
cargo fmt
cargo clippy --all-targets
```

Run `cargo fmt` and `cargo test` before you call something done. Tree-sitter grammars are **dev-dependencies, used only by tests**. The binary links none of them. Users build grammars at run time with `rrrev lang enable <name>` into `~/.local/share/rrrev/grammars`, so don't add a grammar crate to `[dependencies]`.

## Layout

- `src/main.rs`: CLI (clap subcommands such as `stack`, `jj`, `pr`, `lang` and `arch`) and the main loop that carries out `Effect`s.
- `src/app/`: review state and everything that changes it. **Nothing in `app` touches the terminal or the disk.** Keys come in as `Action`s, and anything that needs the outside world goes back out as an `Effect`. Keep it that way. Shared test fixtures live in `src/app/test_support.rs`.
- `src/ui.rs`, `src/ui/`: rendering only.
- `src/keymap.rs` turns keys into actions. `src/help.rs` is the `?` overlay. **When you add or change a key or a `:` command, update both.**
- `src/diff/`: the source-agnostic diff model and the `DiffSource` trait (`git.rs`, `jj.rs`, `stack.rs`). jj is read through git in a colocated workspace. New sources go behind the trait.
- `src/organizer/`: the `:organize` planner behind a trait. The only backend today is the `claude` CLI (override it with `RRREV_CLAUDE`).
- `src/languages/`: the language registry (`languages.toml`, which pins grammar commits) and the tree-sitter queries in `queries/<lang>/{highlights,scopes,plumbing}.scm`. Files in other languages fall back to indentation.
- `src/lsp/`: language servers, found in Neovim's Mason folder (or on `PATH` for ones with `comes_with`, like Swift's), for `gd`, `gr` and `K`.
- `src/arch/`: the architecture view's config (`.rrrev/arch.toml`), plus per-language import and function extraction.
- `src/github.rs`, `src/pr_picker.rs`: PR mode through the `gh` CLI. A PR is checked out into `.git/rrrev/worktrees/pr-N` so the LSPs work.
- `skills/rrrev-arch/SKILL.md`: the agent skill for writing `.rrrev/arch.toml`. **If you change the config format or `rrrev arch check`, update the skill too.**

## Conventions

- **Split big files.** When a module starts doing several things, break it into submodules, the way `app.rs` became `src/app/`. Don't keep piling onto one file.
- **Use plain words in anything the user sees** (help text, prompts, CLI flags, messages). Write "last commit" or "from this commit to that one", not `HEAD~1` or `A..B` jargon. Code comments and docs follow the same short, plain style. Every module opens with a `//!` line saying what it's for.
- **Small panes and light themes are the normal case.** Check layouts at narrow widths: the sidebar becomes a popup there, and long lines wrap. Check colours in both light and dark terminals.
- **Guard empty input.** A clean working tree, an empty diff, or a file with no hunks must not panic. Earlier crashes came from slicing and indexing past the end in `view.rs` and `anim.rs`.
- **External tools are optional and found at run time:** `gh` (which also has to work against GitHub Enterprise hosts, so don't assume github.com), `gh stack`, `jj`, `claude`, Mason LSPs, and `git` plus `cc` for building grammars. When one is missing, say so clearly instead of failing.
- **Deliberately out of scope:** having the app send comments to an AI agent itself. `Y` copies a brief and `--export md` pipes them, so the user keeps control of their own agent session. See `TODO.md` under "Deferred on purpose".

## Working with the owner

- When asked for an overview of new features (usually to write the README), keep it very brief: a few bullets, no prose.
