# Super editor integrations

All production editors should use **`super lsp`** (stdio JSON-RPC) for IntelliSense — not static JSON completion lists.

## The standard library

`super` finds its standard library itself. In this order:

1. `SUPER_STDLIB` or `SUPER_STD`, if one of them names a folder with a library
2. `stdlib/mod.sr` in a folder above the open file, or above the working directory
3. The library beside the installed program: `~/.super/lib/stdlib`
4. The copy inside the program

An editor needs to set nothing. `SUPER_STDLIB=/path/to/stdlib` in the environment of the server
chooses another library.

Canonical import completions use manifest paths: `use std.net.http`, `use std.core.str`, `use std.io.socket`, etc. Short aliases (`use std.http`) still resolve at compile time but completions prefer the full path.

Documentation comments are `///` and `/** … */` on the next declaration, and `//!` and `/*! … */` on the enclosing module or type. The TextMate grammars (VS Code and the TextMate bundle) and the Tree-sitter grammar (Zed, Neovim, Helix) highlight them as documentation, including `` `code` ``, `**bold**`, and `# headings` inside the comment. Hover, completion, signature help, and `super doc` read the same comments from the parser.

## LSP features (`crates/super-lsp`)

| Feature | Notes |
|--------|--------|
| Diagnostics | What `super check` and `super lint` report, and laws that are certainly wrong, while you type. A mistake in an imported file is shown at its `use`, with a link to the place. Other open files count as they are in the editor. |
| Completion | Keywords, `use std.…`, names in scope, `+` exports, methods and fields after `.` |
| Hover | Generic types as they are declared, `Stack[T]`, with the types they are used with; types with sizes and offsets, trait signatures, methods, documentation comments, compile-time values, keywords and sigils |
| Go to definition | Variables, functions, types, type parameters, methods, fields and variants: in this file, in imported files and in the standard library |
| References and rename | Variables, functions, constants, states, types, type parameters and traits, in all files of the project, also inside the holes of texts and in the files with laws. A rename that would not compile is refused with the reason. Fields, methods and variants cannot be renamed yet. |
| Semantic tokens | Exports, mutability, constants, parameters |
| Signature help, inlay hints, outline | Parameters of a call, inferred types, the names a file declares |
| Formatting | The same as `super fmt` |
| Code lens | *Verify law* above each `#law`; it runs `super verify` |

Run the server: `super lsp` (binary from `crates/super-cli`).

## Tests

| What | Command, from the root of the repository |
|------|---------|
| Tree-sitter: the trees in `test/corpus/`, the colours in `test/highlight/` | `cd editors/tree-sitter-super && tree-sitter test` |
| Neovim: the server and the colours | `nvim --headless --clean -u editors/neovim/test.lua` |
| The TextMate grammar alone, with the engine of an installed VS Code | `node editors/vscode/test/grammar.js FOLDER`, where `FOLDER` has `vscode-textmate` and `vscode-oniguruma`; `.sr` files behind it are read too |
| VS Code: the extension and the grammar | `cd editors/vscode && npm run compile && code --extensionDevelopmentPath="$PWD" --extensionTestsPath="$PWD/test" SCRATCH_FOLDER` |
| Zed: the extension in a running Zed | `editors/zed/tests/live.sh`, only on a machine without a user: it changes the settings of Zed |
| Copies of the grammar and of the snippets are equal, every snippet compiles | `cargo test -p super-cli --test editors` |

The tests of Neovim, VS Code and Zed need `super`: `SUPER_BIN` names it for Neovim, the others take it
from the `PATH`. `.github/workflows/editors.yml` runs these three.

`where` is a keyword only in a type with a condition, `Month = i64 where 1 <= it && it <= 12`, and in
the line of the type. For Tree-sitter, `src/scanner.c` finds it; that file is written by hand, the rest
of `src/` comes from `tree-sitter generate`.

## Per-editor

| Editor | Path | Status |
|--------|------|--------|
| VS Code | `editors/vscode/` | Language server, tasks with marks for errors, commands to run, check, test, lint and verify |
| Zed | `editors/zed/` | Highlighting, outline, snippets, icons, language server |
| Tree-sitter | `editors/tree-sitter-super/` | Grammar/highlights; LSP provides semantics |
| TextMate bundle | `editors/textmate/` | Legacy syntax only — pair with any LSP client using `super lsp` |
| Neovim, Helix, others | below | Any editor that speaks LSP can start `super lsp` |

### VS Code

```bash
cd editors/vscode && npm install && npm run package
code --install-extension super-0.1.0.vsix
```

The extension looks for `super` on `PATH`, in `~/.super/bin` and in `target/` of the workspace.
`super.languageServerPath` names another one.

### Zed

See [zed/README.md](zed/README.md). Build/install with `editors/zed/install.sh`.

### Tree-sitter

```bash
cd editors/tree-sitter-super && npx tree-sitter generate && npx tree-sitter build --wasm
```

Zed consumes `grammars/super.wasm`; VS Code uses TextMate unless you wire tree-sitter separately.

### Neovim

Neovim 0.11 or later, in `init.lua`:

```lua
vim.filetype.add({ extension = { sr = "super" } })
vim.lsp.config("super", {
  cmd = { "super", "lsp" },
  filetypes = { "super" },
  root_markers = { "Pod.toml", ".git" },
})
vim.lsp.enable("super")
```

For highlighting without the server, build the parser and copy it with its query to a folder of
`runtimepath`:

```bash
cd editors/tree-sitter-super
mkdir -p ~/.config/nvim/parser ~/.config/nvim/queries/super
tree-sitter build -o ~/.config/nvim/parser/super.so .
cp queries/highlights.scm ~/.config/nvim/queries/super/
```

and start it with `vim.treesitter.start()` in an autocommand for the file type `super`.

### Helix

In `~/.config/helix/languages.toml`:

```toml
[language-server.super-lsp]
command = "super"
args = ["lsp"]

[[language]]
name = "super"
scope = "source.sr"
file-types = ["sr"]
roots = ["Pod.toml"]
comment-token = "//"
block-comment-tokens = { start = "/*", end = "*/" }
indent = { tab-width = 4, unit = "    " }
language-servers = ["super-lsp"]

[[grammar]]
name = "super"
source = { git = "https://github.com/theHamdiz/super-lang", rev = "main", subpath = "editors/tree-sitter-super" }
```

Then run `hx --grammar fetch` and `hx --grammar build`, and copy
`editors/tree-sitter-super/queries` to `~/.config/helix/runtime/queries/super`.
