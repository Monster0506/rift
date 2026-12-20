# Actions

Every built-in action id that `rift.map.set`, `rift.action.run` and action keys accept.

## Arguments

An action that takes arguments appends each one after a `:`, in order: `terminal:scroll:-10`, `editor:goto:line:42`, `window:split:vertical:navigate:left`. From Lua, pass them in `args` instead:

```lua
rift.map.set("n", "<C-e>", "terminal:scroll", { args = { -10 } })
rift.action.run("editor:goto:line", { 42 })
```

Some ids appear twice, once without arguments and once with them (`history:undo_count`, `annotation:activate`). Both forms are valid.

| Shape | Value |
| :-- | :--- |
| `text` | any string; the rest of the id after the `:` |
| `path` | a non-empty file system path |
| `count` | a non-negative integer |
| `int` | a signed integer |
| `char` | exactly one character |
| `motion` | an `editor:move:` id without the prefix, e.g. `word:next` or `find_char:x` |
| `text_object` | `<i\|a\|I\|A>[n\|p]<nesting><object key>`, e.g. `i0w`; see [text_objects.md](text_objects.md) |
| `split_direction` | `horizontal` or `vertical` |
| `split_subcommand` | `current`, `exchange`, `previous`, `equalize`, `file:<path>`, `navigate:<dir>`, `move:<dir>` or `resize:<int>`; `<dir>` is `left`, `right`, `up` or `down` |

## `annotation`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `annotation:activate` |  | Activate the annotation under the cursor |
| `annotation:activate` | `verb`: text | Run a named verb on the annotation under the cursor |
| `annotation:next` |  | Move to the next interactive annotation |
| `annotation:prev` |  | Move to the previous interactive annotation |

## `buffer`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `buffer:next` |  | Switch to the next buffer |
| `buffer:prev` |  | Switch to the previous buffer |
| `buffer:list` |  | Show the buffer list |
| `buffer:edit` |  | Reopen the current file |
| `buffer:edit_force` |  | Reopen the current file, discarding changes |
| `buffer:open` | `path`: text | Open a file |
| `buffer:open_force` | `path`: text | Open a file, discarding changes |

## `clipboard`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `clipboard:open` |  | Open the clipboard ring |
| `clipboard:put_after` |  | Paste from the clipboard ring after the cursor |
| `clipboard:put_before` |  | Paste from the clipboard ring before the cursor |
| `clipboard:cycle_older` |  | Replace the last paste with the next older entry |
| `clipboard:cycle_newer` |  | Replace the last paste with the next newer entry |
| `clipboard:put_system_after` |  | Paste from the system clipboard after the cursor |
| `clipboard:put_system_before` |  | Paste from the system clipboard before the cursor |

## `editor`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `editor:move:left` |  | Move the cursor one character left |
| `editor:move:right` |  | Move the cursor one character right |
| `editor:move:up` |  | Move the cursor one line up |
| `editor:move:down` |  | Move the cursor one line down |
| `editor:move:line:start` |  | Move to the start of the line |
| `editor:move:line:end` |  | Move to the end of the line |
| `editor:move:file:start` |  | Move to the start of the file |
| `editor:move:file:end` |  | Move to the end of the file |
| `editor:move:page:up` |  | Move one page up |
| `editor:move:page:down` |  | Move one page down |
| `editor:move:word:next` |  | Move to the next word |
| `editor:move:word:prev` |  | Move to the previous word |
| `editor:move:bigword:next` |  | Move to the next whitespace-delimited word |
| `editor:move:bigword:prev` |  | Move to the previous whitespace-delimited word |
| `editor:move:paragraph:next` |  | Move to the next paragraph |
| `editor:move:paragraph:prev` |  | Move to the previous paragraph |
| `editor:move:sentence:next` |  | Move to the next sentence |
| `editor:move:sentence:prev` |  | Move to the previous sentence |
| `editor:move:match:next` |  | Move to the next search match |
| `editor:move:match:prev` |  | Move to the previous search match |
| `editor:move:word:end` |  | Move to the end of the current or next word |
| `editor:move:find_char` | `ch`: char | Move to the next occurrence of a character on the line |
| `editor:move:find_char_back` | `ch`: char | Move to the previous occurrence of a character on the line |
| `editor:move:till_char` | `ch`: char | Move to just before the next occurrence of a character on the line |
| `editor:move:till_char_back` | `ch`: char | Move to just after the previous occurrence of a character on the line |
| `editor:move:find:repeat` |  | Repeat the last character find in the same direction |
| `editor:move:find:repeat_back` |  | Repeat the last character find in the opposite direction |
| `editor:move:to_line` | `line`: count | Move linewise to a 0-indexed line |
| `editor:move:text_object` | `object`: text_object | Select a text object for the pending operator |
| `editor:delete_line` |  | Delete the current line |
| `editor:delete_char` |  | Delete the character under the cursor |
| `editor:delete_back` |  | Delete the character before the cursor |
| `editor:toggle_debug` |  | Toggle the debug overlay |
| `editor:redraw` |  | Redraw the screen |
| `editor:reload` |  | Reload the current buffer from disk |
| `editor:save` |  | Save the current buffer |
| `editor:save_and_quit` |  | Save the current buffer and quit |
| `editor:quit` |  | Quit the editor |
| `editor:submit` |  | Submit the command line or search |
| `editor:history_up` |  | Recall the previous command-line entry |
| `editor:history_down` |  | Recall the next command-line entry |
| `editor:dot_repeat` |  | Repeat the last change |
| `editor:run` | `command`: text | Run an ex command line |
| `editor:goto:last` |  | Go to the last line |
| `editor:goto:line` | `line`: count | Go to a 1-indexed line |
| `editor:search` | `pattern`: text | Search forward for a pattern |
| `editor:delete_word_back` |  | Delete the word before the cursor |
| `editor:delete` | `motion`: motion | Delete over a motion |
| `editor:change_line_end` |  | Change to the end of the line |
| `editor:delete_line_end` |  | Delete to the end of the line |
| `editor:yank_line_end` |  | Yank to the end of the line |
| `editor:insert` | `ch`: char | Insert a character |
| `editor:quit_key` |  | Quit as the q key does |
| `editor:find_char` |  | Find the next typed character on the line |
| `editor:find_char_back` |  | Find the previous typed character on the line |
| `editor:till_char` |  | Move to just before the next typed character on the line |
| `editor:till_char_back` |  | Move to just after the previous typed character on the line |
| `editor:replace_char` |  | Replace characters with the next typed character |
| `editor:select_register` |  | Select a register or, in Normal mode, jump to the first nonblank character on a marked line (A-Z) |
| `editor:set_mark` |  | Set a global mark (a-z or A-Z, stored as uppercase) or type ' again to return to the previous mark jump |
| `editor:jump_to_mark_exact` |  | Jump to the exact position of a global mark (a-z or A-Z) |
| `editor:insert_register` |  | Insert the contents of the next typed register |
| `editor:surround` |  | Start a surround (sd, sc, sg) |
| `editor:surround_line` |  | Surround the whole line in a pending sg |

## `explorer`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `explorer:open` |  | Open the file explorer |
| `explorer:toggle_hidden` |  | Toggle hidden files in the file explorer |
| `explorer:open_dir` | `path`: path | Open the file explorer on a directory |

## `git`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `git:help` |  | Show the key reference for the git buffer |

## `git_log`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `git_log:rebase` |  | Rebase from the commit under the cursor |

## `git_rebase`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `git_rebase:abort` |  | Abort the rebase |
| `git_rebase:move_up` |  | Move the commit up |
| `git_rebase:move_down` |  | Move the commit down |
| `git_rebase:pick` |  | Pick the commit |
| `git_rebase:squash` |  | Squash the commit |
| `git_rebase:fixup` |  | Fix up the commit |
| `git_rebase:edit` |  | Stop to edit the commit |
| `git_rebase:drop` |  | Drop the commit |
| `git_rebase:toggle_fold` |  | Toggle the commit body preview |
| `git_rebase:reword` |  | Reword the commit message |

## `git_status`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `git_status:open` |  | Open the git status buffer |
| `git_status:commit` |  | Open a new commit message |
| `git_status:commit_amend` |  | Amend the HEAD commit message |
| `git_status:commit_fixup` |  | Commit staged changes as a fixup of HEAD |

## `history`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `history:undo` |  | Undo the last change |
| `history:redo` |  | Redo the last undone change |
| `history:checkpoint` |  | Record an undo checkpoint |
| `history:undo_count` |  | Undo the last change |
| `history:undo_count` | `count`: count | Undo a number of changes |
| `history:redo_count` |  | Redo the last undone change |
| `history:redo_count` | `count`: count | Redo a number of changes |
| `history:goto` | `seq`: count | Go to an undo sequence number |

## `lsp`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `lsp:definition` |  | Go to the definition under the cursor |
| `lsp:references` |  | List references to the symbol under the cursor |
| `lsp:hover` |  | Show hover documentation |
| `lsp:rename` |  | Rename the symbol under the cursor |
| `lsp:code_action` |  | Show code actions |
| `lsp:format` |  | Format the current buffer |
| `lsp:diagnostic:next` |  | Jump to the next diagnostic |
| `lsp:diagnostic:prev` |  | Jump to the previous diagnostic |
| `lsp:diagnostics_panel` |  | Open the diagnostics panel |

## `messages`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `messages:open` |  | Open the messages buffer |

## `mode`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `mode:normal` |  | Enter Normal mode |
| `mode:insert` |  | Enter Insert mode before the cursor |
| `mode:insert_after` |  | Enter Insert mode after the cursor |
| `mode:insert_line_start` |  | Enter Insert mode at the first non-blank of the line |
| `mode:insert_line_end` |  | Enter Insert mode at the end of the line |
| `mode:open_line_below` |  | Open a line below and enter Insert mode |
| `mode:open_line_above` |  | Open a line above and enter Insert mode |
| `mode:command` |  | Enter Command mode |
| `mode:search` |  | Enter Search mode |
| `mode:visual` |  | Enter charwise Visual mode |
| `mode:visual_line` |  | Enter linewise Visual mode |
| `mode:visual_block` |  | Enter blockwise Visual mode |
| `mode:replace` |  | Enter Replace mode |

## `notifications`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `notifications:clear` |  | Clear all notifications |
| `notifications:clear_last` |  | Clear the most recent notification |
| `notifications:clear_all` |  | Clear all notifications and the command line |

## `operator`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `operator:delete` |  | Delete over the next motion or the selection |
| `operator:change` |  | Change over the next motion or the selection |
| `operator:yank` |  | Yank over the next motion or the selection |
| `operator:delete_lines` |  | Delete the selected lines |
| `operator:change_lines` |  | Change the selected lines |
| `operator:yank_lines` |  | Yank the selected lines |

## `plugin`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `plugin` | `id`: text | Run a plugin-registered action |

## `regions`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `regions:toggle` |  | Toggle the regions list |
| `regions:down` |  | Move down the regions list |
| `regions:up` |  | Move up the regions list |
| `regions:select` |  | Jump to the region under the cursor |
| `regions:drop` |  | Drop the region under the cursor |

## `search`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `search:clear` |  | Clear search highlights |

## `selection`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `selection:replace` | `ch`: char | Replace every selected character |
| `selection:swap_ends` |  | Swap the active end of the selection |
| `selection:occurrence_next` |  | Add the next occurrence of the last region |
| `selection:occurrence_prev` |  | Add the previous occurrence of the last region |
| `selection:add_surround` | `ch`: char, `delim_count`: count | Surround every region with a delimiter |
| `selection:expand` |  | Grow the region to the enclosing text object |
| `selection:shrink` |  | Undo the last region expansion |

## `terminal`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `terminal:exit` |  | Leave terminal Insert mode |
| `terminal:scroll_up` |  | Scroll the terminal up 5 lines |
| `terminal:scroll_down` |  | Scroll the terminal down 5 lines |
| `terminal:scroll_page_up` |  | Scroll the terminal up 20 lines |
| `terminal:scroll_page_down` |  | Scroll the terminal down 20 lines |
| `terminal:open` |  | Open a terminal with the default shell |
| `terminal:run` | `command`: text | Open a terminal running a command |
| `terminal:scroll` | `lines`: int | Scroll the terminal (positive is up) |

## `undotree`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `undotree:open` |  | Open the undo tree |

## `window`

| Action | Arguments | Description |
| :-- | :--- | :--- |
| `window:split` | `direction`: split_direction, `subcommand`: split_subcommand | Split, focus, move or resize windows |

## Buffer-kind actions

These actions work only in a buffer of one kind. Map them with the `kind` option, e.g. `rift.map.set("n", "o", "explorer:select", { kind = "directory" })`. None of them takes arguments.

### `directory`

| Action | Description |
| :-- | :--- |
| `explorer:select` | Open the entry under the cursor |
| `explorer:parent` | Go to the parent directory |
| `explorer:close` | Close the file explorer |
| `explorer:refresh` | Re-read the directory |

### `undotree`

| Action | Description |
| :-- | :--- |
| `undotree:select` | Go to the undo state under the cursor |
| `undotree:close` | Close the undo tree |
| `undotree:refresh` | Redraw the undo tree |
| `undotree:next` | Move to the next undo state |
| `undotree:prev` | Move to the previous undo state |

### `messages`

| Action | Description |
| :-- | :--- |
| `messages:refresh` | Reload the message log |

### `registers`

| Action | Description |
| :-- | :--- |
| `registers:close` | Close the registers buffer and return to the previous buffer |

### `clipboard`

| Action | Description |
| :-- | :--- |
| `clipboard:select` | Edit the clipboard entry under the cursor |
| `clipboard:new` | Start a new clipboard entry |
| `clipboard:refresh` | Reload the clipboard ring |
| `clipboard:close` | Close the clipboard ring |

### `clipboard_entry`

| Action | Description |
| :-- | :--- |
| `clipboard:entry:close` | Return to the clipboard ring |

### `location_list`

| Action | Description |
| :-- | :--- |
| `location_list:select` | Jump to the location under the cursor |
| `location_list:code_action` | Request code actions for the diagnostic under the cursor |
| `location_list:close` | Close the location list |

### `regions`

| Action | Description |
| :-- | :--- |
| `regions:close` | Close the regions list |

### `buffer_list`

| Action | Description |
| :-- | :--- |
| `buffer_list:select` | Switch to the buffer under the cursor |
| `buffer_list:close` | Close the buffer list |

### `git_status`

| Action | Description |
| :-- | :--- |
| `git_status:select` | Open the file or hunk under the cursor |
| `git_status:stage` | Stage the file or hunk under the cursor |
| `git_status:unstage` | Unstage the file or hunk under the cursor |
| `git_status:toggle_stage` | Toggle staging of the file or hunk under the cursor |
| `git_status:discard` | Discard the change under the cursor |
| `git_status:toggle_expand` | Toggle the inline diff of the file under the cursor |
| `git_status:next_hunk` | Move to the next hunk |
| `git_status:prev_hunk` | Move to the previous hunk |
| `git_status:blame` | Blame the file under the cursor |
| `git_status:rebase` | Rebase onto the upstream branch |

### `git_blame`

| Action | Description |
| :-- | :--- |
| `git_blame:walk_back` | Blame the parent of the commit under the cursor |
| `git_blame:walk_forward` | Return to the previous blame |
| `git_blame:close` | Close the blame view |

### `git_log`

| Action | Description |
| :-- | :--- |
| `git_log:select` | Toggle the commit under the cursor |
| `git_log:toggle_expand` | Toggle the commit under the cursor |
