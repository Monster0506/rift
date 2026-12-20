# Default Keys

The key bindings rift registers at startup, from `src/keymap/defaults.rs`. Each action is described in [actions.md](actions.md). At runtime, `rift.map.list(mode)` returns these bindings with `owner = "default"`, plus your own mappings.

Keys use rift key notation: `<C-x>` is Ctrl+x, `<S-x>` Shift, `<A-x>` Alt, `<lt>` a literal `<`. A sequence such as `gd` or `<C-w>h` is typed key by key.

To replace a binding, map the same keys in the same mode, e.g. `rift.map.set("t", "<C-\\>", "terminal:exit")`. To bind a buffer-kind key, pass the kind: `rift.map.set("n", "o", "explorer:select", { kind = "directory" })`.

## Modes

Bindings listed under both Normal and Operator-pending also work as motions after an operator such as `d` or `c`. Each heading shows the mode name that `rift.map.set` accepts.

### Normal (`n`)

| Keys | Action | Description |
| :-- | :--- | :--- |
| `<Space>ca` | `lsp:code_action` | Show code actions |
| `<Space>e` | `lsp:diagnostics_panel` | Open the diagnostics panel |
| `<Space>f` | `lsp:format` | Format the current buffer |
| `<Space>g` | `git_status:open` | Open the git status buffer |
| `<Space>rn` | `lsp:rename` | Rename the symbol under the cursor |
| `-` | `explorer:open` | Open the file explorer |
| `"` | `editor:select_register` | Select a register or, in Normal mode, jump to the first nonblank character on a marked line (A-Z) |
| `'` | `editor:set_mark` | Set a global mark (a-z or A-Z, stored as uppercase) or type ' again to return to the previous mark jump |
| `` ` `` | `editor:jump_to_mark_exact` | Jump to the exact position of a global mark (a-z or A-Z) |
| `.` | `editor:dot_repeat` | Repeat the last change |
| `/` | `mode:search` | Enter Search mode |
| `:` | `mode:command` | Enter Command mode |
| `?` | `editor:toggle_debug` | Toggle the debug overlay |
| `A` | `mode:insert_line_end` | Enter Insert mode at the end of the line |
| `C` | `editor:change_line_end` | Change to the end of the line |
| `D` | `editor:delete_line_end` | Delete to the end of the line |
| `I` | `mode:insert_line_start` | Enter Insert mode at the first non-blank of the line |
| `K` | `lsp:hover` | Show hover documentation |
| `M` | `selection:occurrence_prev` | Add the previous occurrence of the last region |
| `O` | `mode:open_line_above` | Open a line above and enter Insert mode |
| `P` | `clipboard:put_before` | Paste from the clipboard ring before the cursor |
| `R` | `mode:replace` | Enter Replace mode |
| `V` | `mode:visual_line` | Enter linewise Visual mode |
| `Y` | `editor:yank_line_end` | Yank to the end of the line |
| `[a` | `annotation:prev` | Move to the previous interactive annotation |
| `[d` | `lsp:diagnostic:prev` | Jump to the previous diagnostic |
| `]a` | `annotation:next` | Move to the next interactive annotation |
| `]d` | `lsp:diagnostic:next` | Jump to the next diagnostic |
| `a` | `mode:insert_after` | Enter Insert mode after the cursor |
| `gP` | `clipboard:put_system_before` | Paste from the system clipboard before the cursor |
| `gd` | `lsp:definition` | Go to the definition under the cursor |
| `gp` | `clipboard:put_system_after` | Paste from the system clipboard after the cursor |
| `gr` | `lsp:references` | List references to the symbol under the cursor |
| `gv` | `regions:toggle` | Toggle the regions list |
| `i` | `mode:insert` | Enter Insert mode before the cursor |
| `m` | `selection:occurrence_next` | Add the next occurrence of the last region |
| `<C-n>` | `clipboard:cycle_older` | Replace the last paste with the next older entry |
| `o` | `mode:open_line_below` | Open a line below and enter Insert mode |
| `p` | `clipboard:put_after` | Paste from the clipboard ring after the cursor |
| `<C-p>` | `clipboard:cycle_newer` | Replace the last paste with the next newer entry |
| `q` | `editor:quit_key` | Quit as the q key does |
| `r` | `editor:replace_char` | Replace characters with the next typed character |
| `<C-r>` | `history:redo` | Redo the last undone change |
| `s` | `editor:surround` | Start a surround (sd, sc, sg) |
| `u` | `history:undo` | Undo the last change |
| `v` | `mode:visual` | Enter charwise Visual mode |
| `<C-v>` | `mode:visual_block` | Enter blockwise Visual mode |
| `<C-w>,` | `editor:run::split :resize -5` | Shorten the window |
| `<C-w>.` | `editor:run::split :resize 5` | Heighten the window |
| `<C-w><lt>` | `editor:run::vsplit :resize -5` | Narrow the window |
| `<C-w>=` | `editor:run::split :=` | Equalize window sizes |
| `<C-w>>` | `editor:run::vsplit :resize 5` | Widen the window |
| `<C-w>H` | `editor:run::split :H` | Move the window to the far left |
| `<C-w>J` | `editor:run::split :J` | Move the window to the bottom |
| `<C-w>K` | `editor:run::split :K` | Move the window to the top |
| `<C-w>L` | `editor:run::split :L` | Move the window to the far right |
| `<C-w>W` | `editor:run::split :w` | Focus the previous window |
| `<C-w>h` | `editor:run::split :l` | Focus the window to the left |
| `<C-w><C-h>` | `editor:run::split :l` | Focus the window to the left |
| `<C-w>j` | `editor:run::split :d` | Focus the window below |
| `<C-w><C-j>` | `editor:run::split :d` | Focus the window below |
| `<C-w>k` | `editor:run::split :u` | Focus the window above |
| `<C-w><C-k>` | `editor:run::split :u` | Focus the window above |
| `<C-w>l` | `editor:run::split :r` | Focus the window to the right |
| `<C-w><C-l>` | `editor:run::split :r` | Focus the window to the right |
| `<C-w><C-w>` | `editor:run::split :w` | Focus the previous window |
| `<C-w>x` | `editor:run::split :x` | Exchange with the previous window |
| `x` | `editor:delete_char` | Delete the character under the cursor |
| `<Enter>` | `annotation:activate` | Activate the annotation under the cursor |
| `<Esc>` | `mode:normal` | Enter Normal mode |
| `$` | `editor:move:line:end` | Move to the end of the line |
| `(` | `editor:move:sentence:prev` | Move to the previous sentence |
| `)` | `editor:move:sentence:next` | Move to the next sentence |
| `0` | `editor:move:line:start` | Move to the start of the line |
| `F` | `editor:find_char_back` | Find the previous typed character on the line |
| `G` | `editor:goto:last` | Go to the last line |
| `N` | `editor:move:find:repeat_back` | Repeat the last character find in the opposite direction |
| `T` | `editor:till_char_back` | Move to just after the previous typed character on the line |
| `b` | `editor:move:word:prev` | Move to the previous word |
| `c` | `operator:change` | Change over the next motion or the selection |
| `d` | `operator:delete` | Delete over the next motion or the selection |
| `e` | `editor:move:word:end` | Move to the end of the current or next word |
| `f` | `editor:find_char` | Find the next typed character on the line |
| `gg` | `editor:move:file:start` | Move to the start of the file |
| `h` | `editor:move:left` | Move the cursor one character left |
| `j` | `editor:move:down` | Move the cursor one line down |
| `k` | `editor:move:up` | Move the cursor one line up |
| `l` | `editor:move:right` | Move the cursor one character right |
| `n` | `editor:move:find:repeat` | Repeat the last character find in the same direction |
| `t` | `editor:till_char` | Move to just before the next typed character on the line |
| `w` | `editor:move:word:next` | Move to the next word |
| `y` | `operator:yank` | Yank over the next motion or the selection |
| `{` | `editor:move:paragraph:prev` | Move to the previous paragraph |
| `}` | `editor:move:paragraph:next` | Move to the next paragraph |
| `<Home>` | `editor:move:line:start` | Move to the start of the line |
| `<C-Home>` | `editor:move:file:start` | Move to the start of the file |
| `<End>` | `editor:move:line:end` | Move to the end of the line |
| `<C-End>` | `editor:move:file:end` | Move to the end of the file |
| `<PageUp>` | `editor:move:page:up` | Move one page up |
| `<PageDown>` | `editor:move:page:down` | Move one page down |
| `<Up>` | `editor:move:up` | Move the cursor one line up |
| `<C-Up>` | `editor:move:paragraph:prev` | Move to the previous paragraph |
| `<Down>` | `editor:move:down` | Move the cursor one line down |
| `<C-Down>` | `editor:move:paragraph:next` | Move to the next paragraph |
| `<Left>` | `editor:move:left` | Move the cursor one character left |
| `<C-Left>` | `editor:move:word:prev` | Move to the previous word |
| `<Right>` | `editor:move:right` | Move the cursor one character right |
| `<C-Right>` | `editor:move:word:next` | Move to the next word |

### Insert (`i`)

| Keys | Action | Description |
| :-- | :--- | :--- |
| `<C-r>` | `editor:insert_register` | Insert the contents of the next typed register |
| `<C-w>` | `editor:delete_word_back` | Delete the word before the cursor |
| `<Enter>` | `editor:insert:\n` | Insert a character |
| `<Esc>` | `mode:normal` | Enter Normal mode |
| `<Tab>` | `editor:insert:\t` | Insert a character |
| `<BS>` | `editor:delete_back` | Delete the character before the cursor |
| `<Del>` | `editor:delete_char` | Delete the character under the cursor |
| `<Home>` | `editor:move:line:start` | Move to the start of the line |
| `<End>` | `editor:move:line:end` | Move to the end of the line |
| `<PageUp>` | `editor:move:page:up` | Move one page up |
| `<PageDown>` | `editor:move:page:down` | Move one page down |
| `<Up>` | `editor:move:up` | Move the cursor one line up |
| `<Down>` | `editor:move:down` | Move the cursor one line down |
| `<Left>` | `editor:move:left` | Move the cursor one character left |
| `<C-Left>` | `editor:move:word:prev` | Move to the previous word |
| `<Right>` | `editor:move:right` | Move the cursor one character right |
| `<C-Right>` | `editor:move:word:next` | Move to the next word |

### Command (`c`)

| Keys | Action | Description |
| :-- | :--- | :--- |
| `<C-n>` | `editor:history_down` | Recall the next command-line entry |
| `<C-p>` | `editor:history_up` | Recall the previous command-line entry |
| `<C-r>` | `editor:insert_register` | Insert the contents of the next typed register |
| `<C-w>` | `editor:delete_word_back` | Delete the word before the cursor |
| `<Enter>` | `editor:submit` | Submit the command line or search |
| `<Esc>` | `mode:normal` | Enter Normal mode |
| `<BS>` | `editor:delete_back` | Delete the character before the cursor |
| `<Del>` | `editor:delete_char` | Delete the character under the cursor |
| `<Home>` | `editor:move:line:start` | Move to the start of the line |
| `<End>` | `editor:move:line:end` | Move to the end of the line |
| `<Up>` | `editor:history_up` | Recall the previous command-line entry |
| `<Down>` | `editor:history_down` | Recall the next command-line entry |
| `<Left>` | `editor:move:left` | Move the cursor one character left |
| `<C-Left>` | `editor:move:word:prev` | Move to the previous word |
| `<Right>` | `editor:move:right` | Move the cursor one character right |
| `<C-Right>` | `editor:move:word:next` | Move to the next word |

### Search (`s`)

| Keys | Action | Description |
| :-- | :--- | :--- |
| `<C-n>` | `editor:history_down` | Recall the next command-line entry |
| `<C-p>` | `editor:history_up` | Recall the previous command-line entry |
| `<C-r>` | `editor:insert_register` | Insert the contents of the next typed register |
| `<C-w>` | `editor:delete_word_back` | Delete the word before the cursor |
| `<Enter>` | `editor:submit` | Submit the command line or search |
| `<Esc>` | `mode:normal` | Enter Normal mode |
| `<BS>` | `editor:delete_back` | Delete the character before the cursor |
| `<Del>` | `editor:delete_char` | Delete the character under the cursor |
| `<Home>` | `editor:move:line:start` | Move to the start of the line |
| `<End>` | `editor:move:line:end` | Move to the end of the line |
| `<Up>` | `editor:history_up` | Recall the previous command-line entry |
| `<Down>` | `editor:history_down` | Recall the next command-line entry |
| `<Left>` | `editor:move:left` | Move the cursor one character left |
| `<C-Left>` | `editor:move:word:prev` | Move to the previous word |
| `<Right>` | `editor:move:right` | Move the cursor one character right |
| `<C-Right>` | `editor:move:word:next` | Move to the next word |

### Terminal (`t`)

| Keys | Action | Description |
| :-- | :--- | :--- |
| `<C-/>` | `terminal:exit` | Leave terminal Insert mode |
| `<C-d>` | `terminal:scroll:-10` | Scroll the terminal (positive is up) |
| `<C-u>` | `terminal:scroll:10` | Scroll the terminal (positive is up) |

### Terminal Normal (`tn`)

| Keys | Action | Description |
| :-- | :--- | :--- |
| `<C-d>` | `terminal:scroll:-10` | Scroll the terminal (positive is up) |
| `<C-u>` | `terminal:scroll:10` | Scroll the terminal (positive is up) |

### Visual (`v`)

| Keys | Action | Description |
| :-- | :--- | :--- |
| `<Space>` | `selection:expand` | Grow the region to the enclosing text object |
| `<S-Space>` | `selection:shrink` | Undo the last region expansion |
| `C` | `operator:change_lines` | Change the selected lines |
| `D` | `operator:delete_lines` | Delete the selected lines |
| `O` | `selection:swap_ends` | Swap the active end of the selection |
| `P` | `clipboard:put_before` | Paste from the clipboard ring before the cursor |
| `X` | `operator:delete_lines` | Delete the selected lines |
| `Y` | `operator:yank_lines` | Yank the selected lines |
| `c` | `operator:change` | Change over the next motion or the selection |
| `d` | `operator:delete` | Delete over the next motion or the selection |
| `o` | `selection:swap_ends` | Swap the active end of the selection |
| `p` | `clipboard:put_after` | Paste from the clipboard ring after the cursor |
| `r` | `editor:replace_char` | Replace characters with the next typed character |
| `x` | `operator:delete` | Delete over the next motion or the selection |
| `y` | `operator:yank` | Yank over the next motion or the selection |

### Operator-pending (`o`)

| Keys | Action | Description |
| :-- | :--- | :--- |
| `"` | `editor:select_register` | Select a register or, in Normal mode, jump to the first nonblank character on a marked line (A-Z) |
| `$` | `editor:move:line:end` | Move to the end of the line |
| `(` | `editor:move:sentence:prev` | Move to the previous sentence |
| `)` | `editor:move:sentence:next` | Move to the next sentence |
| `0` | `editor:move:line:start` | Move to the start of the line |
| `F` | `editor:find_char_back` | Find the previous typed character on the line |
| `G` | `editor:goto:last` | Go to the last line |
| `N` | `editor:move:find:repeat_back` | Repeat the last character find in the opposite direction |
| `T` | `editor:till_char_back` | Move to just after the previous typed character on the line |
| `b` | `editor:move:word:prev` | Move to the previous word |
| `c` | `operator:change` | Change over the next motion or the selection |
| `d` | `operator:delete` | Delete over the next motion or the selection |
| `e` | `editor:move:word:end` | Move to the end of the current or next word |
| `f` | `editor:find_char` | Find the next typed character on the line |
| `gg` | `editor:move:file:start` | Move to the start of the file |
| `h` | `editor:move:left` | Move the cursor one character left |
| `j` | `editor:move:down` | Move the cursor one line down |
| `k` | `editor:move:up` | Move the cursor one line up |
| `l` | `editor:move:right` | Move the cursor one character right |
| `n` | `editor:move:find:repeat` | Repeat the last character find in the same direction |
| `t` | `editor:till_char` | Move to just before the next typed character on the line |
| `w` | `editor:move:word:next` | Move to the next word |
| `y` | `operator:yank` | Yank over the next motion or the selection |
| `{` | `editor:move:paragraph:prev` | Move to the previous paragraph |
| `}` | `editor:move:paragraph:next` | Move to the next paragraph |
| `<Home>` | `editor:move:line:start` | Move to the start of the line |
| `<C-Home>` | `editor:move:file:start` | Move to the start of the file |
| `<End>` | `editor:move:line:end` | Move to the end of the line |
| `<C-End>` | `editor:move:file:end` | Move to the end of the file |
| `<PageUp>` | `editor:move:page:up` | Move one page up |
| `<PageDown>` | `editor:move:page:down` | Move one page down |
| `<Up>` | `editor:move:up` | Move the cursor one line up |
| `<C-Up>` | `editor:move:paragraph:prev` | Move to the previous paragraph |
| `<Down>` | `editor:move:down` | Move the cursor one line down |
| `<C-Down>` | `editor:move:paragraph:next` | Move to the next paragraph |
| `<Left>` | `editor:move:left` | Move the cursor one character left |
| `<C-Left>` | `editor:move:word:prev` | Move to the previous word |
| `<Right>` | `editor:move:right` | Move the cursor one character right |
| `<C-Right>` | `editor:move:word:next` | Move to the next word |

## Buffer kinds

These bindings apply only in a buffer of the named kind, on top of the mode bindings.

### `directory`

| Keys | Action | Description |
| :-- | :--- | :--- |
| `-` | `explorer:parent` | Go to the parent directory |
| `H` | `explorer:toggle_hidden` | Toggle hidden files in the file explorer |
| `<Enter>` | `explorer:select` | Open the entry under the cursor |
| `<Esc>` | `explorer:close` | Close the file explorer |
| `<BS>` | `explorer:parent` | Go to the parent directory |

### `undotree`

| Keys | Action | Description |
| :-- | :--- | :--- |
| `j` | `undotree:next` | Move to the next undo state |
| `k` | `undotree:prev` | Move to the previous undo state |
| `<Enter>` | `undotree:select` | Go to the undo state under the cursor |
| `<Esc>` | `undotree:close` | Close the undo tree |

### `registers`

| Keys | Action | Description |
| :-- | :--- | :--- |
| `<Esc>` | `registers:close` | Close the registers buffer and return to the previous buffer |

### `clipboard`

| Keys | Action | Description |
| :-- | :--- | :--- |
| `n` | `clipboard:new` | Start a new clipboard entry |
| `r` | `clipboard:refresh` | Reload the clipboard ring |
| `<Enter>` | `clipboard:select` | Edit the clipboard entry under the cursor |
| `<Esc>` | `clipboard:close` | Close the clipboard ring |

### `clipboard_entry`

| Keys | Action | Description |
| :-- | :--- | :--- |
| `<Esc>` | `clipboard:entry:close` | Return to the clipboard ring |

### `location_list`

| Keys | Action | Description |
| :-- | :--- | :--- |
| `<Space>` | `location_list:code_action` | Request code actions for the diagnostic under the cursor |
| `q` | `location_list:close` | Close the location list |
| `<Enter>` | `location_list:select` | Jump to the location under the cursor |

### `regions`

| Keys | Action | Description |
| :-- | :--- | :--- |
| `c` | `operator:change` | Change over the next motion or the selection |
| `d` | `operator:delete` | Delete over the next motion or the selection |
| `j` | `regions:down` | Move down the regions list |
| `k` | `regions:up` | Move up the regions list |
| `q` | `regions:close` | Close the regions list |
| `x` | `regions:drop` | Drop the region under the cursor |
| `y` | `operator:yank` | Yank over the next motion or the selection |
| `<Enter>` | `regions:select` | Jump to the region under the cursor |

### `git_status`

| Keys | Action | Description |
| :-- | :--- | :--- |
| `-` | `git_status:toggle_stage` | Toggle staging of the file or hunk under the cursor |
| `=` | `git_status:toggle_expand` | Toggle the inline diff of the file under the cursor |
| `X` | `git_status:discard` | Discard the change under the cursor |
| `[c` | `git_status:prev_hunk` | Move to the previous hunk |
| `]c` | `git_status:next_hunk` | Move to the next hunk |
| `b` | `git_status:blame` | Blame the file under the cursor |
| `ca` | `git_status:commit_amend` | Amend the HEAD commit message |
| `cc` | `git_status:commit` | Open a new commit message |
| `cf` | `git_status:commit_fixup` | Commit staged changes as a fixup of HEAD |
| `cw` | `git_status:commit_amend` | Amend the HEAD commit message |
| `g?` | `git:help` | Show the key reference for the git buffer |
| `r` | `git_status:rebase` | Rebase onto the upstream branch |
| `s` | `git_status:stage` | Stage the file or hunk under the cursor |
| `u` | `git_status:unstage` | Unstage the file or hunk under the cursor |
| `<Enter>` | `git_status:select` | Open the file or hunk under the cursor |

### `git_blame`

| Keys | Action | Description |
| :-- | :--- | :--- |
| `g?` | `git:help` | Show the key reference for the git buffer |
| `<Enter>` | `git_blame:walk_back` | Blame the parent of the commit under the cursor |
| `<Esc>` | `git_blame:close` | Close the blame view |
| `<BS>` | `git_blame:walk_forward` | Return to the previous blame |

### `git_log`

| Keys | Action | Description |
| :-- | :--- | :--- |
| `=` | `git_log:toggle_expand` | Toggle the commit under the cursor |
| `g?` | `git:help` | Show the key reference for the git buffer |
| `r` | `git_log:rebase` | Rebase from the commit under the cursor |
| `<Enter>` | `git_log:select` | Toggle the commit under the cursor |

### `git_rebase_todo`

| Keys | Action | Description |
| :-- | :--- | :--- |
| `=` | `git_rebase:toggle_fold` | Toggle the commit body preview |
| `J` | `git_rebase:move_down` | Move the commit down |
| `K` | `git_rebase:move_up` | Move the commit up |
| `X` | `git_rebase:abort` | Abort the rebase |
| `c` | `git_rebase:reword` | Reword the commit message |
| `dd` | `git_rebase:drop` | Drop the commit |
| `e` | `git_rebase:edit` | Stop to edit the commit |
| `f` | `git_rebase:fixup` | Fix up the commit |
| `g?` | `git:help` | Show the key reference for the git buffer |
| `p` | `git_rebase:pick` | Pick the commit |
| `r` | `git_rebase:reword` | Reword the commit message |
| `s` | `git_rebase:squash` | Squash the commit |
| `<Enter>` | `git_rebase:toggle_fold` | Toggle the commit body preview |

### `buffer_list`

| Keys | Action | Description |
| :-- | :--- | :--- |
| `<Enter>` | `buffer_list:select` | Switch to the buffer under the cursor |
| `<Esc>` | `buffer_list:close` | Close the buffer list |
