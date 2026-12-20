# Commands

The built-in Ex commands, from `src/command_line/commands/definitions.rs`. Type them after `:` in Normal mode, or run them from Lua with `rift.cmd.run("write")`. Commands registered by plugins with `rift.cmd.register` are not listed here.

A command can be typed by its full name, by an alias, or by any prefix that matches only one command.

| Command | Aliases | Completes | Description |
| :-- | :--- | :--- | :--- |
| `:quit` | `q` |  | Close the current buffer |
| `:write` | `w` | file | Save the current file |
| `:wq` |  | file | Save the current file and quit |
| `:edit` | `e` | file | Edit a file |
| `:set` | `se` | option | Set an option |
| `:setlocal` | `setl` | buffer-local option | Set a local option |
| `:notify` |  |  | Show a notification |
| `:redraw` |  |  | Redraw the screen |
| `:reload` |  |  | Reload the plugins |
| `:buffer` | `b` |  | Buffer management |
| `:bnext` | `bn` |  | Next buffer |
| `:bprev` | `bp` |  | Previous buffer |
| `:ls` |  |  | List buffers |
| `:bdelete` | `bd` |  | Delete buffer |
| `:nohighlight` | `noh` |  | Clear search highlights |
| `:substitute` | `s` |  | Search and replace text |
| `:substitute_range` | `s%` |  | Search and replace text in whole file |
| `:undo` | `u` |  | Undo changes |
| `:redo` | `red` |  | Redo changes |
| `:undotree` | `ut` |  | Open undo tree visualization |
| `:messages` | `mes` |  | Open messages log buffer |
| `:clipboard` | `clip` |  | Open clipboard ring index buffer |
| `:registers` | `reg` |  | Edit registers inline. Use :reg " or :reg 0 for the latest yank or delete, and :reg + for the system clipboard. Without a filter, o and O create a named register below or above. Enter adds a line to a text value. On a mark, edit the line or column number or use dd to delete it. Use :w to save |
| `:lsp` |  |  | LSP actions |
| `:file` | `f` | directory | Open file explorer |
| `:terminal` | `term` | file | Open terminal buffer |
| `:git` | `Git`, `G` |  | Run a git subcommand and show its output |
| `:split` | `sp` | file | Horizontal split |
| `:vsplit` | `vs` | file | Vertical split |

## Subcommands

Some commands take a subcommand as their first argument. `:buffer`, `:undo`, `:redo` and `:lsp` take it as a plain word, `:buffer next` or `:lsp format`. `:split` and `:vsplit` take it with a `:` in front, `:split :left` or `:vsplit :resize 5`. Without a subcommand, `:split` and `:vsplit` open a split, on the file argument when one is given.

### `:buffer`

| Subcommand | Aliases | Description |
| :-- | :--- | :--- |
| `next` | `n` | Next buffer |
| `previous` | `prev`, `p` | Previous buffer |
| `list` | `ls`, `l` | List buffers |
| `delete` | `d`, `bd` | Delete buffer |

### `:undo`, `:redo`

| Subcommand | Aliases | Description |
| :-- | :--- | :--- |
| `checkpoint` |  | Create undo checkpoint |

### `:lsp`

| Subcommand | Aliases | Description |
| :-- | :--- | :--- |
| `definition` | `def` | Go to definition |
| `references` | `ref` | Show all references |
| `hover` | `hov` | Show hover documentation |
| `rename` | `rn` | Open rename dialog |
| `code_action` | `ca` | Show code actions |
| `format` | `fmt` | Format document |
| `diagnostic` | `diag` | Navigate diagnostics: diagnostic next / diagnostic prev |
| `diagnostics_panel` | `dp` | Open diagnostics panel |

### `:split`

| Subcommand | Aliases | Description |
| :-- | :--- | :--- |
| `:left` | `:l` | Navigate to left pane |
| `:right` | `:r` | Navigate to right pane |
| `:up` | `:u` | Navigate to pane above |
| `:down` | `:d` | Navigate to pane below |
| `:resize` |  | Resize pane |
| `:move-left` | `:H` | Move window to the left |
| `:move-right` | `:L` | Move window to the right |
| `:move-up` | `:K` | Move window upward |
| `:move-down` | `:J` | Move window downward |
| `:exchange` | `:x` | Swap focused window with previous window |
| `:prev` | `:w` | Focus previously focused window |
| `:equalize` | `:=`, `:eq` | Make all windows equal size |

### `:vsplit`

| Subcommand | Aliases | Description |
| :-- | :--- | :--- |
| `:left` | `:l` | Navigate to left pane |
| `:right` | `:r` | Navigate to right pane |
| `:up` | `:u` | Navigate to pane above |
| `:down` | `:d` | Navigate to pane below |
| `:resize` |  | Resize pane |
| `:move-left` | `:H` | Move window to the left |
| `:move-right` | `:L` | Move window to the right |
| `:move-up` | `:K` | Move window upward |
| `:move-down` | `:J` | Move window downward |
| `:exchange` | `:x` | Swap focused window with previous window |
| `:prev` | `:w` | Focus previously focused window |

`:lsp diagnostic` takes one more word: `:lsp diagnostic next` or `:lsp diagnostic prev`.
