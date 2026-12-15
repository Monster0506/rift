# Options

The built-in options and their default values. Names, types and descriptions come from `src/state/definitions.rs` (global options) and `src/document/definitions.rs` (buffer-local options).

## Setting options

| Form | Effect |
| :-- | :--- |
| `:set name=value` or `:set name value` | Set an option |
| `:set name` | Turn a boolean option on |
| `:set noname` | Turn a boolean option off |
| `:setlocal name=value` | Set a buffer-local option for the current buffer |

An option can be named by its full name, an alias, or any prefix that matches only one option. Booleans accept `true`/`false`, `on`/`off`, `yes`/`no` and `1`/`0`. `:setlocal` accepts only buffer-local options.

From Lua, use `rift.opt.set(name, value, opts)` and `rift.opt.get(name, opts)`. `rift.opt.list()` returns every option with its type and default.

```lua
rift.opt.set("tabwidth", 2, { scope = "buf" })
rift.opt.set("appearance.theme", "nordic")
```

A color is a name (`red`, `darkgrey`, `grey`, …), `#rrggbb` or `#rgb`, `rgb(r, g, b)`, an ANSI 256 index as `ansi256(n)` or a bare `n`, or `none` for the terminal default. Setting `appearance.theme` replaces `appearance.background`, `appearance.foreground` and `appearance.cursor_color`, and clears both selection colors. Set those options after the theme. The color defaults below are the values of the default theme.

## Global options

| Option | Aliases | Type | Default | Description |
| :-- | :--- | :--- | :--- | :--- |
| `command_line.borderstyle` | `clborderstyle` | one of `unicode`, `ascii` | `unicode` | Style of the command line window border |
| `command_line.border_chars` |  | text | `╭╮╰╯─│` | Command line window border characters: top-left, top-right, bottom-left, bottom-right, horizontal, vertical |
| `command_line.width_ratio` |  | number, 0.0–1.0 | `0.6` | Width of command line window as ratio of screen width |
| `command_line.min_width` |  | integer, at least 1 | `40` | Minimum width of command line window in columns |
| `command_line.height` |  | integer, at least 1 | `3` | Height of command line window in rows |
| `command_line.border` |  | boolean | `true` | Show border around command line window |
| `command_line.reverse_video` | `clreverse` | boolean | `false` | Use reverse video for command line window |
| `appearance.background` | `bg` | color | `#282820` | Editor background color |
| `appearance.foreground` | `fg` | color | `#ebdbb2` | Editor foreground color |
| `appearance.cursor_color` | `cursorcolor` | color | `#ff922f` | Cursor block color in Normal mode |
| `appearance.selection_background` | `selbg` | color | `#4f4c3d` | Visual selection background color (default: derived from the theme) |
| `appearance.selection_foreground` | `selfg` | color | `none` | Visual selection text color (default: none, syntax colors show through) |
| `appearance.cursor_speed` | `cursorspeed` | number, 0.0–1.0 | `0.8` | Cursor animation speed: fraction of remaining distance covered per frame (0.0-1.0) |
| `appearance.scroll_duration` |  | integer, 0–1000 | `250` | Scroll animation duration in ms (0 disables animation) |
| `appearance.split_duration` |  | integer, 0–1000 | `250` | Split resize animation duration in ms (0 disables animation) |
| `appearance.window_duration` |  | integer, 0–1000 | `250` | Window open and close animation duration in ms (0 disables animation) |
| `appearance.notification_duration` |  | integer, 0–1000 | `250` | Notification animation duration in ms (0 disables animation) |
| `appearance.theme` | `colorscheme` | one of `light`, `dark`, `gruvbox`, `nordic` | `gruvbox` | Color theme |
| `status_line.show_filename` |  | boolean | `true` | Show filename in status line |
| `status_line.reverse_video` |  | boolean | `false` | Use reverse video for status line |
| `status_line.show_status_line` |  | boolean | `true` | Show status line |
| `status_line.show_dirty` |  | boolean | `true` | Show dirty indicator in status line |
| `clipboard.size` |  | integer, 1–1000 | `10` | Maximum number of entries in the clipboard ring |
| `plugins.cursor_hold_delay` |  | integer, 1–60000 | `400` | Idle time in milliseconds before the CursorHold event fires |
| `plugins.hold_timeout_ms` |  | integer, 0–60000 | `3000` | Maximum time in milliseconds to wait for a save held by a plugin |
| `editor.poll_rate` |  | integer, 1–10000 | `16` | Maximum input wait for backends without event queues (ms) |
| `editor.soft_wrap` | `softwrap` | boolean | `true` | Soft-wrap documents that do not set their own wrap column |
| `editor.wrap_width` |  | integer | `0` | Soft-wrap column for documents that do not set their own (0 = window width) |
| `split.equalize_proportional` | `eqprop` | boolean | `false` | When on, ^w= distributes space proportionally to leaf count; when off, each split gets 50/50 |
| `lsp.debug_log` | `lspdebug` | boolean | `false` | Show LSP protocol debug messages as notifications |
| `lsp.virtual_text` | `lspvt` | boolean | `true` | Render LSP diagnostics as trailing end-of-line virtual text |
| `lsp.diagnostic_tooltip` | `lsptip` | boolean | `true` | Show the diagnostic tooltip for the cursor line |
| `ghostcut` | `gc` | boolean | `true` | Delete d-cuts immediately but grey them out in place until something resolves the paint, instead of removing them from the screen right away |
| `quitonq` | `qq` | boolean | `true` | Make q in normal mode quit the editor immediately, discarding unsaved changes. When off, q behaves like :q |
| `undofile` | `udf` | boolean | `true` | Persist undo history to disk so it survives editor restarts |
| `undodir` | `udir` | path | empty | Directory for persisted undo files (default: <config_dir>/undofiles) |

## Buffer-local options

Each buffer has its own value for these options. `wrap` overrides the global `editor.soft_wrap` and `editor.wrap_width` for its buffer. A file that is opened keeps its own `line_ending` and `bomb`; the defaults apply to new buffers.

| Option | Aliases | Type | Default | Description |
| :-- | :--- | :--- | :--- | :--- |
| `number` | `nu`, `show_line_numbers` | boolean | `true` | Show line numbers |
| `line_ending` | `ff`, `fileformat` | one of `lf`, `crlf`, `unix`, `dos`, `windows` | `lf` | Line ending format (lf/crlf) |
| `expandtabs` | `et`, `expand_tabs` | boolean | `true` | Use spaces instead of tabs |
| `tabwidth` | `tw`, `tab_width` | integer, at least 1 | `4` | Number of spaces per tab |
| `wrap` |  | integer, `auto`, or an expression using `auto` | `auto` | Soft-wrap column (0 = off, n = wrap at column n) |
| `bomb` | `bom` | boolean | `false` | Write a UTF-8 byte order mark when saving |
