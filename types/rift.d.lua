---@meta

---@alias Level "debug"|"info"|"warn"|"error"|"success"
---@alias Mode "normal"|"insert"|"visual"|"visual_line"|"visual_block"|"command"|"replace"|"search"
---@alias RangeKind "char"|"line"|"block"
---@alias OptValue string|number|boolean

---@class Pos
---@field row integer 1-based row
---@field col integer 0-based byte offset into the line text

---@class Range
---@field start Pos
---@field stop Pos
---@field kind? RangeKind

---@class Edit
---@field range Range
---@field text string

---@class Region
---@field anchor Pos
---@field head Pos
---@field kind RangeKind

---@class BufInfo
---@field id integer
---@field path? string
---@field name? string
---@field kind string
---@field filetype? string
---@field dirty boolean
---@field read_only boolean
---@field line_ending "lf"|"crlf"
---@field line_count integer
---@field changedtick integer
---@field can_undo boolean
---@field can_redo boolean
---@field current boolean

---@class WinInfo
---@field id integer
---@field buf Buf
---@field row integer
---@field col integer
---@field rows integer
---@field cols integer
---@field focused boolean
---@field top integer
---@field left integer

---@class Annotation
---@field id integer
---@field kind string
---@field ns? string
---@field range? Range
---@field pos? Pos
---@field line? integer
---@field payload? table
---@field visible boolean
---@field interactive boolean

---@class AnnotateOpts
---@field kind string
---@field ns? string
---@field line? integer
---@field pos? Pos
---@field range? Range
---@field payload? table
---@field visible? boolean
---@field stickiness? string
---@field actions? { verb: string, default?: boolean }[]
---@field face? string
---@field fg? string
---@field bg? string
---@field bold? boolean
---@field italic? boolean
---@field underline? boolean

---@class AnnotationFilter
---@field id? integer
---@field ns? string
---@field kind? string
---@field range? Range
---@field pos? Pos

---@class FindOpts
---@field limit? integer
---@field regex? boolean
---@field ignore_case? boolean

---@class FindMatch
---@field range Range
---@field text string

---@class CloseOpts
---@field force? boolean

---@class SaveOpts
---@field force? boolean
---@field path? string
---@field no_hooks? boolean

---@class ReloadOpts
---@field force? boolean

---@class SplitOpts
---@field direction "left"|"right"|"up"|"down"
---@field buf? Buf|integer
---@field focus? boolean
---@field size? integer

---@class ResizeOpts
---@field direction? "horizontal"|"vertical"
---@field delta? integer

---@class Buf
---@field id integer
local Buf = {}
---@return boolean
function Buf:is_valid() end
---@return BufInfo
function Buf:info() end
---@param first? integer
---@param last? integer
---@return string[]
function Buf:lines(first, last) end
---@param row? integer
---@return string
function Buf:line(row) end
---@param first integer
---@param last integer
---@param rows string[]
function Buf:set_lines(first, last, rows) end
---@param rows string[]
function Buf:append(rows) end
---@param range? Range
---@return string
function Buf:text(range) end
---@param range Range
---@param text string
---@return Pos end position of the inserted text
function Buf:set_text(range, text) end
---@param edits Edit[]
---@return Pos[]
function Buf:apply_edits(edits) end
---@param pos Pos
---@param text string
---@return Pos
function Buf:insert(pos, text) end
---@param range Range
function Buf:delete(range) end
---@param pos? Pos
---@return string
function Buf:word_at(pos) end
---@param pos Pos
---@return integer
function Buf:offset(pos) end
---@param offset integer
---@return Pos
function Buf:pos(offset) end
---@param pattern string
---@param opts? FindOpts
---@return FindMatch[]
function Buf:find(pattern, opts) end
---@param pattern string
---@param replacement string
---@param opts? FindOpts
---@return integer replaced
function Buf:replace(pattern, replacement, opts) end
---@param key string
---@return any
function Buf:var(key) end
---@param key string
---@param value any
function Buf:set_var(key, value) end
---@param name string
---@return OptValue
function Buf:opt(name) end
---@param name string
---@param value OptValue
function Buf:set_opt(name, value) end
---@param name string motion id without the "editor:move:" prefix, e.g. "word:next"
---@param opts? { count?: integer, from?: Pos }
---@return Pos
function Buf:resolve_motion(name, opts) end
---@param spec string "inner:word", "around:paren" or Vim notation such as "iw"
---@param opts? { count?: integer, pos?: Pos }
---@return Range?
function Buf:resolve_textobject(spec, opts) end
---@param count? integer
---@param callback? fun()
function Buf:undo(count, callback) end
---@param count? integer
---@param callback? fun()
function Buf:redo(count, callback) end
function Buf:undo_break() end
---@param seq integer
---@param callback? fun()
function Buf:undo_goto(seq, callback) end
function Buf:undo_join() end
---@param callback? fun()
function Buf:undo_tree(callback) end
---@return Region[]
function Buf:selection() end
---@return string
function Buf:selection_text() end
---@param regions Region[]
function Buf:set_selection(regions) end
---@param win? Win|integer
function Buf:show(win) end
---@param opts? CloseOpts
---@param callback? fun()
function Buf:close(opts, callback) end
---@param opts? SaveOpts
---@param callback? fun()
function Buf:save(opts, callback) end
---@param opts? ReloadOpts
---@param callback? fun()
function Buf:reload(opts, callback) end
---@param opts AnnotateOpts
---@return integer id
function Buf:annotate(opts) end
---@param filter? AnnotationFilter
---@return Annotation[]
function Buf:annotations(filter) end
---@param filter? AnnotationFilter
---@return integer removed
function Buf:unannotate(filter) end
---@param id integer
---@param patch table
function Buf:update_annotation(id, patch) end
---@param ns string
---@param list AnnotateOpts[]
function Buf:set_annotations(ns, list) end
---@param ns string
---@param range Range|TSNode
---@param how string|table highlight group name or style table
---@param opts? { priority?: integer }
function Buf:decorate(ns, range, how, opts) end
---@param pos Pos
---@param client integer|{ id: integer }
---@return table
function Buf:to_lsp(pos, client) end
---@param pos table
---@param client integer|{ id: integer }
---@return Pos
function Buf:from_lsp(pos, client) end

---@class Win
---@field id integer
local Win = {}
---@return boolean
function Win:is_valid() end
---@return WinInfo
function Win:info() end
---@return Buf
function Win:buf() end
---@param buf Buf|integer
function Win:set_buf(buf) end
---@return Pos
function Win:cursor() end
---@param pos Pos
function Win:set_cursor(pos) end
---@return integer top
---@return integer left
function Win:scroll() end
---@param top integer
---@param left integer
function Win:set_scroll(top, left) end
---@return integer first
---@return integer last
function Win:visible_range() end
---@param pos Pos
---@return integer row
---@return integer col
function Win:screen_pos(pos) end
---@param row? integer
function Win:center(row) end
---@param name string
---@return OptValue
function Win:opt(name) end
---@param name string
---@param value OptValue
function Win:set_opt(name, value) end
---@param opts SplitOpts
---@return Win
function Win:split(opts) end
---@param callback? fun()
function Win:focus(callback) end
---@param opts? CloseOpts
---@param callback? fun()
function Win:close(opts, callback) end
---@param dir "left"|"right"|"up"|"down"
---@param callback? fun()
function Win:move(dir, callback) end
---@param other? Win|integer
---@param callback? fun()
function Win:exchange(other, callback) end
---@param opts ResizeOpts
---@param callback? fun()
function Win:resize(opts, callback) end

---@class FloatOpts
---@field title? string
---@field lines? string[]
---@field width? integer
---@field height? integer
---@field row? integer
---@field col? integer
---@field border? string|string[]

---@class Float
local Float = {}
---@return boolean
function Float:is_valid() end
function Float:close() end
---@param opts FloatOpts
function Float:update(opts) end

---@class JobOpts
---@field cmd? string
---@field args? string[]
---@field cwd? string
---@field env? table<string, string>
---@field on_stdout? fun(lines: string[])
---@field on_stderr? fun(lines: string[])
---@field on_exit? fun(code: integer)

---@class JobInfo
---@field id integer
---@field cmd string
---@field args? string[]
---@field shell boolean
---@field cwd? string
---@field plugin? string

---@class JobResult
---@field code integer
---@field stdout string
---@field stderr string

---@class Job
---@field id integer
local Job = {}
---@param data string
---@return boolean
function Job:send(data) end
---@return boolean
function Job:close_stdin() end
---@return boolean
function Job:stop() end
---@return boolean
function Job:is_valid() end
---@return JobInfo?
function Job:info() end

---@class TimerOpts
---@field ["repeat"]? boolean

---@class Timer
---@field id integer
local Timer = {}
---@return boolean stopped
function Timer:stop() end
---@return boolean
function Timer:is_valid() end

---@class TermOpenOpts
---@field cmd? string program to run; the default shell when omitted
---@field args? string[] requires `cmd`
---@field cwd? string
---@field env? table<string, string>
---@field win? Win|integer show the terminal in this window; without it the terminal is not shown

---@class TermCursor
---@field row integer absolute row, numbered like `Term:lines`
---@field col integer byte column into that row's text

---@class TermInfo
---@field buf Buf
---@field rows integer screen height
---@field cols integer screen width
---@field history integer lines in scrollback, 0 on the alternate screen
---@field history_limit integer scrollback limit
---@field lines integer `history + rows`, the valid range of `Term:lines` is `1..lines`
---@field screen_top integer first screen line, `history + 1`
---@field cursor TermCursor
---@field alt_screen boolean
---@field total_scrolled integer lines that entered history since the terminal started; keeps counting after the limit evicts old lines
---@field epoch integer changes when history is invalidated: resize, reset, clear, alternate screen switch, or a burst that outran the grid; discard cached rows when it changes
---@field exited boolean
---@field exit_code? integer absent while running or when the process reported no code

---@class TermSpan
---@field start integer 0-based byte column into `TermLine.text`
---@field stop integer exclusive byte column
---@field fg? string `#rrggbb`, a color name, or `ansiN`; nil is the terminal default
---@field bg? string
---@field bold boolean
---@field italic boolean
---@field underline boolean
---@field inverse boolean
---@field strikethrough boolean

---@class TermLine
---@field text string trailing blank cells with the default background are trimmed; on the cursor row the cells before the cursor are kept
---@field wrapped boolean the row soft-wraps into the next one
---@field spans TermSpan[] only runs with a non-default color or attribute

---@class TermLinesOpts
---@field limit? integer rows allowed in this call, 1..5000 (default 5000); a longer range raises

---@class Term
local Term = {}
---@return Buf
function Term:buf() end
---@return boolean
function Term:is_valid() end
---@param data string bytes written to the terminal as typed input
function Term:send(data) end
---Live read of the terminal state; never scrolls or renders.
---Raises on a terminal created in this callback: use `rift.schedule`.
---@return TermInfo
function Term:info() end
---Live read of grid rows, history included; never scrolls or renders.
---Rows are 1-based from the oldest history line, `-1` is the last row.
---@param first integer
---@param last? integer defaults to the last row
---@param opts? TermLinesOpts
---@return TermLine[]
function Term:lines(first, last, opts) end

---@class TSNode
---@class TSTree
---@class TSQuery

---@class ClipboardEntry
---@field text string
---@field kind RangeKind

---@class NotifyOpts
---@field title? string

---@class EventHandlerOpts
---@field priority? integer
---@field filter? table
---@field group? string
---@field once? boolean

---@class ActionSpec
---@field id string
---@field run fun(ctx: table)
---@field desc? string
---@field args? table
---@field keys? table
---@field command? string
---@field kind? string
---@field touches? string[]
---@field repeatable? boolean

---@class MapOpts
---@field desc? string
---@field kind? string
---@field args? table
---@field buf? Buf|integer
---@field expr? boolean
---@field nowait? boolean

---@class BufCreateOpts
---@field kind? string
---@field scratch? boolean
---@field name? string
---@field title? string
---@field lines? string[]
---@field vars? table<string, any>

---@class Diagnostic
---@field row integer
---@field col integer
---@field end_row? integer
---@field end_col? integer
---@field severity "error"|"warn"|"info"|"hint"
---@field message string
---@field source? string
---@field code? string|integer

---@class LspClient
---@field id integer
---@field name string
---@field language string
---@field root? string
---@field capabilities string[]
---@field state string
---@field encoding string
---@field buffers integer[]

---@class PluginInfo
---@field status "active"|"disabled"|"failed"
---@field error? string
---@field version? string
---@field lazy boolean
---@field ready boolean
---@field handlers table[]
---@field commands string[]
---@field actions string[]
---@field keys table[]
---@field timers integer
---@field jobs integer
---@field options string[]
---@field namespaces string[]

---@class UiSize
---@field rows integer
---@field cols integer

---@class StatusContext
---@field buf Buf
---@field win Win
---@field mode Mode
---@field cursor? Pos
---@field modified boolean
---@field filetype? string
---@field path? string
---@field cols integer

---@class StatusOpts
---@field id string unique per plugin; registering the same id again replaces the item
---@field place? "left"|"right" default "left"; "winbar" raises (no winbar exists)
---@field priority? integer higher priority sits closer to its edge; default 0
---@field render fun(ctx: StatusContext): string? runs when the item is dirty; nil or "" hides it
---@field style? { fg?: string, bg?: string, bold?: boolean, italic?: boolean, underline?: boolean }

---@class StatusItem
---@field id string
local StatusItem = {}
---@return boolean removed
function StatusItem:remove() end
function StatusItem:refresh() end
---@return boolean
function StatusItem:is_valid() end

---@class InputOpts
---@field prompt? string
---@field default? string
---@field complete? string[]|fun(text: string): string[] candidates for Tab

---@class SelectOpts
---@field prompt? string
---@field format? fun(item: any): string

---@class MessagesOpts
---@field limit? integer most recent N entries
---@field level? "info"|"warn"|"error"|"success"
---@field jobs? boolean include job events; default true

---@class MessageEntry
---@field time integer unix seconds
---@field kind "notification"|"job"
---@field level "info"|"warn"|"error"|"success"
---@field message string
---@field job? integer
---@field event? "started"|"progress"|"finished"|"error"|"cancelled"
---@field progress? integer
---@field silent? boolean

---@class EventBase
---@field name string

---@class BufOpenEvent: EventBase
---@field buf Buf
---@field path? string
---@field filetype? string
---@field kind string

---@class BufClosePreEvent: EventBase
---@field buf Buf
---@field path? string
---@field name? string
---@field dirty boolean
---@field cancel fun(): boolean

---@class BufCloseEvent: EventBase
---@field buf Buf
---@field id integer
---@field path? string
---@field name? string
---@field kind string

---@class BufEnterEvent: EventBase
---@field buf Buf

---@class BufLeaveEvent: EventBase
---@field buf Buf
---@field next? Buf

---@class BufSavePreEvent: EventBase
---@field buf Buf
---@field path? string
---@field hold fun(): (fun(): boolean)?
---@field cancel fun(): boolean
---@field set_path fun(path: string)

---@class BufSavePostEvent: EventBase
---@field buf Buf
---@field path? string

---@class BufReloadEvent: EventBase
---@field buf Buf

---@class TextChange
---@field start Pos
---@field old_stop Pos
---@field new_stop Pos
---@field old_text string
---@field new_text string

---@class TextChangedEvent: EventBase
---@field buf Buf
---@field changedtick integer
---@field source string "user" or "plugin:<name>"
---@field changes TextChange[] ordered; each is expressed against the text after the previous one
---@field truncated boolean true when the list is incomplete (over 1000 changes or 64 KiB, or edits that were not recorded)

---@class BufModifiedSetEvent: EventBase
---@field buf Buf
---@field modified boolean

---@class CmdlineEvent: EventBase
---@field type "command"|"search"|"rename"
---@field text string

---@class CmdlineExecutePreEvent: EventBase
---@field line string
---@field cancel fun(reason?: string): boolean

---@class DiagnosticsChangedEvent: EventBase
---@field buf Buf
---@field uri string
---@field counts { error: integer, warn: integer, info: integer, hint: integer }

---@class LspAttachEvent: EventBase
---@field buf Buf
---@field client integer

---@class UndoRedoEvent: EventBase
---@field buf Buf
---@field direction "undo"|"redo"
---@field seq integer

---@class InsertEnterEvent: EventBase
---@field buf Buf
---@field mode Mode

---@class InsertLeaveEvent: EventBase
---@field buf Buf
---@field mode Mode

---@class SearchChangedEvent: EventBase
---@field buf Buf
---@field pattern? string
---@field count integer

---@class OptionSetEvent: EventBase
---@field name string
---@field scope "global"|"buf"|"win"
---@field old any
---@field new any
---@field buf? Buf
---@field win? Win

---@class SelectionChangedEvent: EventBase
---@field buf Buf
---@field regions Region[]

---@class CursorMovedEvent: EventBase
---@field win Win
---@field buf Buf
---@field row integer
---@field col integer

---@class CursorHoldEvent: EventBase
---@field buf Buf
---@field row integer
---@field col integer

---@class ModeChangedEvent: EventBase
---@field from Mode
---@field to Mode

---@class WindowResizedEvent: EventBase
---@field rows integer
---@field cols integer

---@class WinEvent: EventBase
---@field win Win
---@field buf Buf

---@class WinMovedEvent: EventBase
---@field win Win

---@class WinSwappedEvent: EventBase
---@field win1 Win
---@field win2 Win

---@class PluginEvent: EventBase
---@field name string plugin name

---@class JobExitEvent: EventBase
---@field job Job
---@field code integer -1 when the job failed to run

---@class TermOpenEvent: EventBase
---@field buf Buf

---@class TermOutputEvent: EventBase
---@field buf Buf
---@field history integer
---@field total_scrolled integer
---@field epoch integer

---@class TermExitEvent: EventBase
---@field buf Buf
---@field code? integer absent when the process reported no exit code

---@class PasteEvent: EventBase
---@field text string
---@field cancel fun(): boolean

---@class BufRenameEvent: EventBase
---@field buf Buf
---@field old? string
---@field new string

---@class FileTypeSetEvent: EventBase
---@field buf Buf
---@field old? string
---@field new? string

---@class SyntaxUpdatedEvent: EventBase
---@field buf Buf
---@field lang string

---@class LspServerEvent: EventBase
---@field language string
---@field server_name string

---@alias EventName
---| "BufOpen"
---| "BufClosePre"
---| "BufClose"
---| "BufEnter"
---| "BufLeave"
---| "BufSavePre"
---| "BufSavePost"
---| "BufReload"
---| "TextChanged"
---| "UndoRedo"
---| "InsertEnter"
---| "InsertLeave"
---| "SearchChanged"
---| "OptionSet"
---| "SelectionChanged"
---| "CursorMoved"
---| "CursorHold"
---| "ModeChanged"
---| "EditorStart"
---| "EditorQuit"
---| "WindowResized"
---| "WinEnter"
---| "WinLeave"
---| "WinNew"
---| "WinClosed"
---| "WinMoved"
---| "WinSwapped"
---| "PluginLoaded"
---| "PluginUnloaded"
---| "PluginDisabled"
---| "JobExit"
---| "TermOpen"
---| "TermOutput"
---| "TermExit"
---| "Paste"
---| "BufRename"
---| "FileTypeSet"
---| "SyntaxUpdated"
---| "LspServerConnected"
---| "LspServerReady"
---| "LspProgress"
---| "BufModifiedSet"
---| "CmdlineEnter"
---| "CmdlineChanged"
---| "CmdlineLeave"
---| "CmdlineExecutePre"
---| "FocusGained"
---| "FocusLost"
---| "DiagnosticsChanged"
---| "LspAttach"
---| "LspDetach"
---| string

---@class rift
---@field version { major: integer, minor: integer, patch: integer, string: string }
---@field api_level integer
rift = {}

---@overload fun(id: integer|Buf): Buf
---@return Buf
function rift.buf() end
---@param opts BufCreateOpts
---@return Buf
function rift.buf.create(opts) end
---@param name string
---@param opts table
function rift.buf.kind_register(name, opts) end
---@return Buf[]
function rift.buf.list() end
---@param path string
---@return Buf
function rift.buf.open(path) end

---@overload fun(id: integer|Win): Win
---@return Win
function rift.win() end
function rift.win.equalize() end
---@return Win[]
function rift.win.list() end
---@param dir "left"|"right"|"up"|"down"
---@param callback? fun()
function rift.win.navigate(dir, callback) end
---@return Win?
function rift.win.previous() end

---@return Mode
function rift.mode.get() end
---@param mode Mode
---@param callback? fun()
function rift.mode.set(mode, callback) end

---@class OptionTarget
---@field scope? "global"|"buf"|"win"
---@field buf? Buf|integer
---@field win? Win|integer

---@class OptionListOpts
---@field scope? "global"|"buf"|"win"
---@field prefix? string
---@field owner? string

---@param name string
---@param opts? OptionTarget
---@return OptValue?
function rift.opt.get(name, opts) end
---@param name string
---@param value OptValue
---@param opts? OptionTarget
function rift.opt.set(name, value, opts) end
---@param name string
---@param opts? OptionTarget
function rift.opt.reset(name, opts) end
---@param opts? OptionListOpts
---@return table[]
function rift.opt.list(opts) end
---@param name string
---@param spec table
function rift.opt.define(name, spec) end
---@param name string
---@param fn fun(ev: OptionSetEvent)
function rift.opt.on_change(name, fn) end

---@param name EventName
---@param fn fun(ev: table)
---@param opts? EventHandlerOpts
---@return integer handle
function rift.event.on(name, fn, opts) end
---@param name EventName
---@param fn fun(ev: table)
---@param opts? EventHandlerOpts
---@return integer handle
function rift.event.once(name, fn, opts) end
---@param handle integer
function rift.event.off(handle) end
---@param name string
---@param payload? table
function rift.event.emit(name, payload) end
---@param name string
---@return table
function rift.event.group(name) end
---@return string[]
function rift.event.names() end
---@param name string
---@return table
function rift.event.describe(name) end

---@param msg string
---@param level? Level
---@param opts? NotifyOpts
function rift.notify(msg, level, opts) end
---@param level "debug"|"info"|"warn"|"error"
---@param msg string
function rift.log.write(level, msg) end
---@param msg string
---@param ... any
function rift.log.debug(msg, ...) end
---@param msg string
---@param ... any
function rift.log.info(msg, ...) end
---@param msg string
---@param ... any
function rift.log.warn(msg, ...) end
---@param msg string
---@param ... any
function rift.log.error(msg, ...) end

---@param id string
---@param args? table
---@param callback? fun()
function rift.action.run(id, args, callback) end
---@param prefix? string
---@return table[]
function rift.action.list(prefix) end
---@param spec ActionSpec
function rift.action.register(spec) end
---@param id string
function rift.action.del(id) end
---@param modes string|string[]
---@param keys string
---@param rhs string|fun(ctx: table): string?
---@param opts? MapOpts
function rift.map.set(modes, keys, rhs, opts) end
---@param modes string|string[]
---@param keys string
---@param opts? MapOpts
function rift.map.del(modes, keys, opts) end
---@class MapRow
---@field mode string
---@field keys string
---@field rhs string action id, or "function" for Lua callbacks
---@field desc? string
---@field owner string "default", "user" or a plugin name
---@field buf? Buf
---@field kind? string
---@field expr? boolean
---@field nowait? boolean

---@param mode? string
---@param opts? {buf: (Buf|integer)?, kind: string?}
---@return MapRow[]
function rift.map.list(mode, opts) end
---@param name string
---@param fn fun(args: string[])
---@param opts? table
function rift.cmd.register(name, fn, opts) end
---@return table[]
function rift.cmd.list() end
---@param line string
---@param callback? fun()
function rift.cmd.run(line, callback) end

---@param kind string
---@param opts table
function rift.annotation.register_kind(kind, opts) end
---@param kind string
---@param verb string
---@param target fun(ctx: table)|string
function rift.annotation.on_action(kind, verb, target) end
---@param kind string
---@param fn fun(ctx: table)
function rift.annotation.on_enter(kind, fn) end
---@param kind string
---@param fn fun(ctx: table)
function rift.annotation.on_leave(kind, fn) end

---@param ns string
---@param list Diagnostic[]
---@param opts? table
function rift.diagnostic.set(ns, list, opts) end
---@param opts? table
---@return Diagnostic[]
function rift.diagnostic.get(opts) end
---@param ns string
---@param opts? table
function rift.diagnostic.clear(ns, opts) end
---@param opts? table
---@return integer
function rift.diagnostic.count(opts) end
---@param opts? table
function rift.diagnostic.next(opts) end
---@param opts? table
function rift.diagnostic.prev(opts) end

---@return ClipboardEntry[]
function rift.clipboard.ring() end
---@return string?
function rift.clipboard.system.get() end
---@param callback? fun(err: string?, text: string?)
---@return string?
function rift.clipboard.system.refresh(callback) end
---@param text string
function rift.clipboard.system.set(text) end
---@param name? string
---@return ClipboardEntry?
function rift.reg.get(name) end
---@param name? string
---@param text string
---@param kind? RangeKind
function rift.reg.set(name, text, kind) end
---@return string[]
function rift.reg.list() end

---@return string?
function rift.search.pattern() end
---@param pattern? string
function rift.search.set_pattern(pattern) end

---@param opts FloatOpts
---@return Float
function rift.ui.float(opts) end
---@return Float[]
function rift.ui.floats() end
---@return UiSize
function rift.ui.size() end
function rift.ui.redraw() end
---@param opts? MessagesOpts
---@param cb fun(err: string?, entries: MessageEntry[])
function rift.ui.messages(opts, cb) end
---@param opts StatusOpts
---@return StatusItem
function rift.ui.status(opts) end
---@param opts InputOpts
---@param cb fun(text: string?) text is nil when cancelled
function rift.ui.input(opts, cb) end
---@param items any[]
---@param opts? SelectOpts
---@param cb fun(item: any?, index: integer?) both nil when cancelled
function rift.ui.select(items, opts, cb) end
---@param msg string
---@param choices? string[] "&" marks the hotkey; default { "&Yes", "&No" }
---@param cb fun(choice: integer?) nil when cancelled
function rift.ui.confirm(msg, choices, cb) end
---@param cb fun(err: string?, key: string) key in key notation, e.g. "a", "<C-x>", "<Esc>"
function rift.input.getchar(cb) end

---@param opts JobOpts
---@return Job
function rift.job.start(opts) end
---@param line string
---@param opts? JobOpts
---@return Job
function rift.job.shell(line, opts) end
---@return Job[]
function rift.job.list() end
---@layer Lua
---@param cmd string|string[]
---@param opts? JobOpts|fun(err: string?, result: JobResult)
---@param cb? fun(err: string?, result: JobResult)
---@return Job
function rift.job.run(cmd, opts, cb) end

---Raises `not supported: terminal emulation is not compiled in` in builds without terminal emulation.
---@param opts? TermOpenOpts
---@return Term
function rift.term.open(opts) end
---@param buf Buf|integer
---@return Term?
function rift.term.of(buf) end
---@return Term[]
function rift.term.list() end

---@param ms integer
---@param fn fun()
---@param opts? TimerOpts
---@return Timer
function rift.timer.start(ms, fn, opts) end
---@return Timer[]
function rift.timer.list() end
---@param fn fun()
---@return Timer
function rift.defer(fn) end
---@layer Lua
---@param fn fun()
function rift.schedule(fn) end
---@layer Lua
---@generic F: fun(...)
---@param fn F
---@param ms integer
---@return F
function rift.debounce(fn, ms) end

---@class GitOpts
---@field cwd? string
---@field path? string
---@field rev? string

---@class GitBranch
---@field oid? string
---@field head? string
---@field upstream? string
---@field ahead integer
---@field behind integer

---@class GitStatusEntry
---@field path string
---@field orig_path? string
---@field index_state string
---@field worktree_state string
---@field is_staged boolean
---@field is_unstaged boolean
---@field kind "ordinary"|"renamed_or_copied"|"unmerged"|"untracked"|"ignored"
---@field score? string

---@class GitStatus
---@field branch GitBranch
---@field entries GitStatusEntry[]
---@field head_subject? string

---@class GitCommit
---@field sha string
---@field short_sha string
---@field author_name string
---@field author_email string
---@field author_time integer
---@field subject string
---@field body string
---@field parents string[]

---@class GitHunkLine
---@field kind "context"|"addition"|"deletion"
---@field content string
---@field old_lineno? integer
---@field new_lineno? integer

---@class GitHunk
---@field root string
---@field path string
---@field staged boolean
---@field old_start integer
---@field old_lines integer
---@field new_start integer
---@field new_lines integer
---@field header string
---@field lines GitHunkLine[]
local GitHunk = {}
---@param indices integer[] 1-based indices into `lines` naming changed lines
---@return GitHunk
function GitHunk:select(indices) end

---@param path? string
---@param cb fun(err: string?, root: string?)
function rift.git.root(path, cb) end
---@param opts? GitOpts
---@param cb fun(err: string?, branch: GitBranch?)
function rift.git.branch(opts, cb) end
---@param opts? GitOpts|{ignored: boolean?}
---@param cb fun(err: string?, status: GitStatus?)
function rift.git.status(opts, cb) end
---@param opts? GitOpts|{staged: boolean?, untracked: boolean?, context: integer?}
---@param cb fun(err: string?, hunks: GitHunk[]?)
function rift.git.hunks(opts, cb) end
---@param hunk GitHunk an unstaged hunk
---@param cb fun(err: string?, applied: boolean?)
function rift.git.stage_hunk(hunk, cb) end
---@param hunk GitHunk a staged hunk
---@param cb fun(err: string?, applied: boolean?)
function rift.git.unstage_hunk(hunk, cb) end
---@param hunk GitHunk an unstaged hunk
---@param cb fun(err: string?, applied: boolean?)
function rift.git.discard_hunk(hunk, cb) end
---@param row integer
---@param opts? GitOpts
---@param cb fun(err: string?, blame: table?)
function rift.git.blame(row, opts, cb) end
---@param opts? GitOpts|{limit: integer?}
---@param cb fun(err: string?, commits: GitCommit[]?)
function rift.git.log(opts, cb) end
---@param args string[]
---@param opts? GitOpts
---@param cb fun(err: string?, result: table?)
function rift.git.run(args, opts, cb) end
---@layer Lua
---@generic F: fun(...)
---@param fn F
---@param ms integer
---@return F
function rift.throttle(fn, ms) end

---@param path string
---@param opts? { max_bytes?: integer }
---@param cb? fun(err: string?, text: string?)
---@return string?
---@return string? err
function rift.fs.read(path, opts, cb) end
---@param path string
---@param text string
---@param opts? table
---@param cb? fun(err: string?)
function rift.fs.write(path, text, opts, cb) end
---@param dir string
---@param opts? { limit?: integer }
---@param cb? fun(err: string?, entries: table[]?)
---@return table[]?
function rift.fs.list(dir, opts, cb) end
---@param path string
---@param cb? fun(err: string?, stat: table?)
---@return table?
function rift.fs.stat(path, cb) end
---@param path string
---@param opts? table
---@param cb? fun(err: string?)
function rift.fs.mkdir(path, opts, cb) end
---@param from string
---@param to string
---@param cb? fun(err: string?)
function rift.fs.rename(from, to, cb) end
---@param path string
---@param opts? table
---@param cb? fun(err: string?)
function rift.fs.remove(path, opts, cb) end
---@param pattern string
---@param opts? { limit?: integer }
---@param cb? fun(err: string?, paths: string[]?)
---@return string[]?
function rift.fs.glob(pattern, opts, cb) end
---@return string
function rift.fs.cwd() end
---@param path string
function rift.fs.chdir(path) end
---@param path string
---@return boolean
function rift.fs.exists(path) end
---@param markers string|string[]
---@param from? string
---@return string?
function rift.fs.root(markers, from) end
---@param path string
---@return string
function rift.fs.basename(path) end
---@param path string
---@return string
function rift.fs.dirname(path) end
---@param ... string
---@return string
function rift.fs.joinpath(...) end
function rift.fs.watch(...) end

---@param name string
---@return string?
function rift.env.get(name) end
---@return table<string, string>
function rift.env.all() end
---@param name string
---@param value? string
function rift.env.set(name, value) end
---@return table
function rift.sys.info() end
---@param target string
function rift.sys.open(target) end
---@return number
function rift.sys.now() end

---@layer Lua
---@param value any
---@return string
function rift.json.encode(value) end
---@layer Lua
---@param text string
---@return any
function rift.json.decode(text) end
---@layer Lua
---@param value any
---@return string
function rift.inspect(value) end

---@param name? string
---@return string
function rift.help(name) end
---@param name string
---@param replacement function
function rift.override(name, replacement) end
---@param prefix? string
---@return table[]
function rift.api.list(prefix) end
---@param name string
---@return table
function rift.api.describe(name) end

---@param group string
---@param style table
function rift.highlight.set(group, style) end
---@param group string
---@return table?
function rift.highlight.get(group) end
---@param group? string
function rift.highlight.reset(group) end
---@return string[]
function rift.highlight.groups() end

---@param spec table
function rift.filetype.register(spec) end
---@param path string
---@param lines? string[]
---@return string?
function rift.filetype.detect(path, lines) end
---@return table[]
function rift.filetype.list() end
---@param lang string
---@param so_path string
---@param fn_name string
function rift.grammar.register(lang, so_path, fn_name) end

---@return string?
function rift.plugin.current() end
---@return string
function rift.plugin.dir() end
---@return string[]
function rift.plugin.list() end
---@param name? string
---@return PluginInfo
function rift.plugin.info(name) end
---@param name string
function rift.plugin.unload(name) end
---@param name string
function rift.plugin.enable(name) end
---@param name string
function rift.plugin.disable(name) end
---@param name string
function rift.plugin.reload(name) end
---@param name string
---@param opts table
function rift.plugin.config(name, opts) end
---@param dir string
function rift.plugin.add_package_path(dir) end
---@param name string
---@return any
function rift.plugin.require(name) end

---@return string[]
function rift.treesitter.languages() end
---@param path string
---@return string?
function rift.treesitter.language_for_path(path) end
---@param opts? { buf?: Buf|integer }
---@return string?
function rift.treesitter.get_language(opts) end
---@param opts? { buf?: Buf|integer }
---@return TSTree?
function rift.treesitter.get_tree(opts) end
---@param opts? { buf?: Buf|integer }
---@return TSTree[]
function rift.treesitter.get_trees(opts) end
---@param opts? { buf?: Buf|integer, row?: integer, col?: integer, named?: boolean, injections?: boolean }
---@return TSNode?
function rift.treesitter.get_node(opts) end
---@param lang string
---@param text string
---@return TSTree
function rift.treesitter.parse(lang, text) end
---@param lang string
---@param source string
---@return TSQuery
function rift.treesitter.query(lang, source) end
---@param lang string
---@param kind "highlights"|"injections"
---@return TSQuery?
function rift.treesitter.get_query(lang, kind) end
---@param lang string
---@param kind "highlights"|"injections"
---@return string?
function rift.treesitter.get_query_source(lang, kind) end
---@param lang string
---@param kind "highlights"|"injections"
---@param source? string
function rift.treesitter.set_query(lang, kind, source) end
---@param row? integer
---@param col? integer
---@param opts? { buf?: Buf|integer }
---@return table[]
function rift.treesitter.captures_at(row, col, opts) end
---@param lang? string
---@param opts? { buf?: Buf|integer }
function rift.treesitter.start(lang, opts) end
---@param opts? { buf?: Buf|integer }
function rift.treesitter.stop(opts) end

---@param opts table
function rift.lsp.register(opts) end
---@param opts? { language?: string, buf?: Buf|integer }
---@return LspClient[]
function rift.lsp.clients(opts) end
---@param client integer|LspClient
---@param method string
---@param params? table
---@param callback? fun(err: table?, result: any)
---@return integer request_id
function rift.lsp.request(client, method, params, callback) end
---@param client integer|LspClient
---@param request_id integer
function rift.lsp.cancel(client, request_id) end
---@param client integer|LspClient
---@param method string
---@param params? table
function rift.lsp.notify(client, method, params) end
---@param event string
---@param fn fun(...)
---@return integer handle
function rift.lsp.on(event, fn) end
function rift.lsp.definition() end
function rift.lsp.references() end
function rift.lsp.hover() end
function rift.lsp.format() end
function rift.lsp.code_action() end
---@param new_name string
function rift.lsp.rename(new_name) end
