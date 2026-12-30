//! What the `?` overlay lists. Kept apart from the keymap so it reads as a
//! reference; update it alongside `keymap.rs`.

pub struct Section {
    pub title: &'static str,
    /// `(keys, what they do)`.
    pub entries: &'static [(&'static str, &'static str)],
}

pub const SECTIONS: &[Section] = &[
    Section {
        title: "Moving",
        entries: &[
            (
                "j / k",
                "line down / up (counts work: 5j); the column stays where you put it",
            ),
            ("h / l", "character left / right, on code lines"),
            (
                "w / b / e",
                "next word / back to a word's start / to a word's end, on to the next line; W / B / E for WORDs",
            ),
            ("0 / ^ / $", "start of the line / first non-blank / end"),
            (
                "f / F / t",
                "to the next / previous character typed, or just before the next (counts work: 2f()",
            ),
            ("C-d / C-u", "half a page down / up"),
            ("gg / G", "top / bottom of the page"),
            ("]c / [c   } / {", "next / previous hunk"),
            ("]f / [f", "next / previous file or stack page"),
            ("]u / [u", "next / previous unreviewed hunk"),
            ("]m / [m", "next / previous comment"),
            ("zt / zz / zb", "scroll the cursor to top / middle / bottom"),
            (":<n>", "go to line n of the file"),
        ],
    },
    Section {
        title: "Reading around a change",
        entries: &[
            (
                "[e / ]e",
                "20 more lines of the file above / below the hunk (counts work: 3[e)",
            ),
            ("ze", "the whole function, impl or class the hunk is in"),
            ("zE", "back to the hunks as git shows them"),
            (
                "Enter",
                "the whole file at the cursor, read-only (the old one from a removed line), changes marked in the gutter",
            ),
            (
                "in the file",
                "the same motions and / search; ]c / [c next / previous change; q or Esc back to the diff",
            ),
            (
                "Enter in the file",
                "edit it in Neovim at the cursor; when it quits the diff reloads with your edits. Only the version on disk opens, not the old side or another commit",
            ),
            (
                "gd / gy / gi",
                "the definition, type or implementation of the symbol under the cursor, from its language server: in the diff when it shows that line, else in the file",
            ),
            (
                "gr",
                "every reference to the symbol under the cursor; ● marks those the diff shows, Tab lists only them, Enter goes there",
            ),
            (
                "gh",
                "what the language server says about the symbol under the cursor: its type, signature and docs, titled with the file it's declared in",
            ),
            ("C-o", "back to where gd or gr jumped from"),
            (
                "breadcrumbs",
                "the line above the diff shows the file and the definitions around the cursor",
            ),
            (
                "y / n",
                "the first time the cursor reaches a language whose grammar isn't built, rrrev asks to build it: y builds it in the background, for highlighting and breadcrumbs; n leaves it plain until `rrrev lang enable`",
            ),
            (
                "tinted words",
                "within a changed line, the words that changed",
            ),
            (
                "-",
                "hide / show removed lines: the file as it is now, with the additions still marked",
            ),
            (
                "I",
                "jj stacks: the change sets made to each layer since rrrev first saw it, or the whole stack again",
            ),
            (
                "o",
                "change sets: the latest first (the default), or layer by layer, oldest first within a layer",
            ),
            (
                "O",
                "jj stacks: after asking, the stack as it is now is what `I` lists change sets since",
            ),
            (":reset-original", "the same as `O`, without asking"),
        ],
    },
    Section {
        title: "Searching",
        entries: &[
            (
                "/text",
                "search the whole diff (case-insensitive unless it has capitals)",
            ),
            ("*", "search for the word under the cursor, without moving"),
            ("n / N", "next / previous match"),
            ("Esc", "clear the highlight"),
            (
                "<space><space>",
                "find a file: the review's files rank higher, the rest of the repository comes after. A `.grep-scope` file at the root (one folder per line) keeps the rest to those folders. Enter opens a changed file in the diff, any other in the file view; C-o comes back",
            ),
            (
                "in the finder",
                "type to narrow down; ↑ / ↓ or C-n / C-p move; Esc closes",
            ),
        ],
    },
    Section {
        title: "Reviewing",
        entries: &[
            (
                "r",
                "toggle the hunk reviewed; on a header, everything under it",
            ),
            (
                "R",
                "toggle the whole file under the cursor; on a stack page's header, the whole page",
            ),
        ],
    },
    Section {
        title: "Comments",
        entries: &[
            ("c", "comment on the line or hunk; on a comment, edit it"),
            ("V / v, then c", "select lines, then comment on them"),
            ("C", "write the comment in $EDITOR"),
            ("dd", "delete the comment under the cursor"),
            (
                "gc   :comments",
                "every comment in a list: Enter goes to it, dd marks it ✗ and dd again dismisses it, Y copies them all",
            ),
            (
                "in the box",
                "Enter save · Alt-Enter newline · C-o $EDITOR · Esc cancel",
            ),
        ],
    },
    Section {
        title: "Asking the AI",
        entries: &[
            (
                "a",
                "ask about the line, selection or hunk; Claude can read the whole repository",
            ),
            ("A", "show / hide the answers; Esc hides them too"),
            ("C-e / C-y", "scroll the answers"),
            ("X", "forget every question and answer, after a y / n"),
            (
                ":ask cancel / clear",
                "stop the question being answered / forget them all (asks first)",
            ),
        ],
    },
    Section {
        title: "Walkthrough",
        entries: &[
            (
                ":walkthrough",
                "pick a walkthrough: one you have, or a new one of everything (in a stack, all layers or the layer under the cursor) or of a part you describe. Claude explains each step on the left and shows what it needs on the right (hunks, other code, examples), in the order that's easiest to follow, by the layers of `.rrrev/arch.toml` when there is one. It reads the repository, so it takes a while",
            ),
            (
                "gw",
                "open the walkthrough you had open, on the slide you left; the picker when there's none",
            ),
            ("h / l   ← / →", "previous / next slide (also p / n, Space)"),
            ("g / G", "first / last slide"),
            (
                "j / k   C-d / C-u",
                "scroll the code: each piece under its own header, the lines a step points at marked ▍",
            ),
            ("J / K   C-e / C-y", "scroll the explanation"),
            (
                "r",
                "mark the slide's hunks reviewed; on the last slide, the plumbing too",
            ),
            (
                "Enter",
                "close it on the code at the top of the slide, in the diff, to read around it, comment or ask",
            ),
            ("q / Esc", "close it"),
        ],
    },
    Section {
        title: "Tour",
        entries: &[
            (
                "rrrev tour [what]",
                "a tour of the project as it is, written by Claude: the big picture first (its parts, the ideas the code passes around, where things go, its house rules), then journeys that follow one thing through the code. With `what`, it follows that right away",
            ),
            (
                "the tour menu",
                "home in a tour: your tours (with how far you got and whether their code moved since), the team's from `.rrrev/tours`, the journeys the tours suggest, one of your own, and the map (`:arch`). q quits",
            ),
            (
                "Enter (on a slide)",
                "open the slide's file in Neovim at the lines it points at",
            ),
        ],
    },
    Section {
        title: "Architecture",
        entries: &[
            (
                "ga   :arch",
                "the review drawn on the project's layers, from `.rrrev/arch.toml`: one band per layer, each module (file) a box, the selected one's uses drawn as lines. `rrrev arch skill` prints the skill that has an agent write the config",
            ),
            (
                "colours",
                "cyan: what the selection uses · magenta: what uses it · green: a use the review adds · grey: one it removes · red: a use the layers' may_use rules don't allow",
            ),
            (
                "hjkl   arrows",
                "the next box along the row, or in the row above / below",
            ),
            (
                "f",
                "show the changed modules and their neighbours, only the changed ones, or every module",
            ),
            (
                "Enter",
                "focus on the module: what uses it on the left, what it uses on the right; there, h / l / j / k pick one, Enter moves the focus onto it, Backspace or C-o goes back",
            ),
            (
                "s",
                "show or hide the functions the review adds, changes or removes in each box (name, parameters, return type); in the focus view, j / k on the middle box walks them and Enter opens the highlighted one's change in the diff (o still opens the file's first change), lines join each to the modules on the left that call it, and highlighting one of those shows which functions it calls. Who calls what comes from the language server's references when the files on disk are the version shown (`:lsp` says which servers run); until it answers, or without one, it goes by name, and the panel says which",
            ),
            ("o", "the module's changes, in the diff; ga comes back"),
            ("r", "mark all of the module's changes reviewed, or not"),
            (
                "Tab / S-Tab   :arch <view>",
                "with a [[view]] per app in the config (a backend, a frontend), the next / previous view, or the one named; :arch opens on the view the review changes most, and the tabs at the top show how many modules each one changes",
            ),
            ("q / Esc", "out of the focus view, then back to the diff"),
            (
                ":arch all   :arch layer",
                "in a stack, the view shows the layer the cursor is in; :arch all shows the whole stack instead, until :arch layer. The title says which",
            ),
            (
                ":arch reload",
                "read it again, e.g. after editing the config",
            ),
        ],
    },
    Section {
        title: "Wrapping up",
        entries: &[
            ("S   :verdict", "what you went through, and your verdict"),
            (
                "on the verdict page",
                "a approve · r request changes · c comment · m message · x clear · e export · p post to the pull request (`rrrev pr`)",
            ),
            (
                "Y",
                "copy every comment as `path:line` and what you wrote, to paste into an agent; then y dismisses them, n keeps them",
            ),
            ("y", "copy the line, selection, hunk or comment"),
        ],
    },
    Section {
        title: "Layout",
        entries: &[
            (
                "za / zo / zc",
                "toggle / open / close the fold under the cursor: a plumbing run, a hunk header, or else the file",
            ),
            (
                "zR / zM",
                "open / close every fold (zM folds plumbing hunks again)",
            ),
            (
                "Enter",
                "on a file or hunk header or a plumbing row, toggle its fold; on a code line, open the whole file there",
            ),
            (
                "Tab",
                "focus the sidebar / the diff; on a narrow screen, open / close it as a pop-up",
            ),
            (
                "s",
                "show / hide the sidebar (the pop-up on a narrow screen)",
            ),
            ("gf", "the files"),
            (
                "L",
                "the files list grouped by the layers in .rrrev/arch.toml, top layer first, or as they come again; ]f / [f and ]u / [u follow it. Inside a layer, files follow the order the change runs in, as trees: each file nothing in the layer leads to, with the files it leads to under it. ▶ marks where the change starts. In a stack, each stack layer split into those layers, or whole again. Only with that file",
            ),
            (
                "T   :theme",
                "pick a colour theme, shown as you move; Enter keeps it, Esc goes back. Its dark or light variant follows the OS",
            ),
        ],
    },
    Section {
        title: "Commits",
        entries: &[
            (
                "gl   :commits",
                "the review's commits in the sidebar, newest first, by layer in a stack, each with its age, files and lines changed; j / k there show one on the right, under its message. Changes not committed yet are on top. A review of only those lists the commits the branch adds under them, or the latest ones on main",
            ),
            (
                "]l / [l",
                "next / previous commit, from the diff too (counts work: 2]l)",
            ),
            ("]s / [s", "in a stack, the next / previous layer's commits"),
            (
                "gf",
                "the files of the commit in the sidebar, one at a time; gl lists the commits again",
            ),
            (
                "q   gl",
                "back to the review, where you left it (after `rrrev commits`, q quits). Commits are only for looking: nothing is marked, commented or saved there",
            ),
        ],
    },
    Section {
        title: "Stacks (rrrev stack)",
        entries: &[
            (
                "gs",
                "the stack: each layer against the one below, and what isn't committed yet as a group of its own on top",
            ),
            (
                "]s / [s",
                "next / previous layer, in the stack or the files (counts work: 2]s)",
            ),
            (
                "gu",
                "go to where a layer above changes the line under the cursor (or anything in its hunk); again to go further up, C-o to come back. ↑ marks those lines and hunks, and comments on them say they may be addressed",
            ),
        ],
    },
    Section {
        title: "Commands",
        entries: &[
            (":walkthrough", "pick a walkthrough to open or write"),
            (
                ":walkthrough all / layer",
                "write one of everything, or of the stack layer under the cursor",
            ),
            (
                ":walkthrough about <what>",
                "write one of only that part of the change, in your words",
            ),
            (
                ":walkthrough cancel / clear",
                "stop writing one / forget them all (they go by themselves once the change moves on)",
            ),
            (
                ":tour about <what>",
                "in a tour: follow that through the code, in your words",
            ),
            (
                ":tour share",
                "in a tour: write the tour open into `.rrrev/tours`, for the team to commit",
            ),
            (
                ":tour cancel / clear",
                "in a tour: stop writing one / forget yours",
            ),
            (":comments", "the list of every comment"),
            (":export [md|json] [path]", "write the comments to a file"),
            (
                ":theme [name]",
                "the theme picker, or straight to a theme: terminal, one, nord, gruvbox, solarized, tomorrow, github",
            ),
            (
                ":lsp [restart]",
                "how the language servers are doing, or start them again. They come from Mason's folder (Swift's comes with Xcode); `rrrev lang list` shows which are there",
            ),
            (":w / :q", "save / quit"),
            ("?", "this help"),
        ],
    },
];
