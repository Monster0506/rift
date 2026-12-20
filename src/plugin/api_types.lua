---@alias Level "debug"|"info"|"warn"|"error"|"success"
---@alias ModeSet "normal"|"insert"|"visual"|"visual_line"|"visual_block"|"command"|"replace"|"search"
---@alias Mode ModeSet|"rename"|"operator_pending"
---@alias RangeKind "char"|"line"|"block"
---@alias OptValue string|number|boolean|table

---@class Pos
---@field row integer 1-based row
---@field col integer 0-based byte offset into the line text

---@class Range
---@field start Pos
---@field stop Pos
---@field kind? "char"|"line"

---@class Edit
---@field range Range
---@field text string

---@class Region
---@field anchor Pos
---@field head Pos
---@field kind RangeKind

---@class LocationEntry
---@field uri string
---@field line integer 0-based LSP line
---@field col integer 0-based LSP character offset
---@field display string single-line display text

---@class WinLayoutLeaf
---@field win Win
---@class WinLayoutSplit
---@field direction "horizontal"|"vertical"
---@field ratio number
---@field first WinLayout
---@field second WinLayout
---@alias WinLayout WinLayoutLeaf|WinLayoutSplit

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
---@field height integer
---@field width integer
---@field current boolean
---@field top integer
---@field left integer

---@class Annotation
---@field id integer
---@field kind string
---@field owner string
---@field plugin? string
---@field ns? string
---@field range? Range
---@field pos? Pos
---@field row? integer
---@field payload? any
---@field visible boolean
---@field interactive boolean

---@class AnnotationEntryOpts
---@field kind string
---@field row? integer
---@field pos? Pos
---@field range? Range
---@field payload? table
---@field visible? boolean
---@field stickiness? "persist"|"delete"
---@field actions? (string|{ verb: string, default?: boolean })[]
---@field face? string
---@field style? table
---@field adornment? { text?: string, placement?: "leading"|"trailing"|"overlay"|"conceal", face?: string, style?: table }
---@field priority? integer

---@class AnnotateOpts: AnnotationEntryOpts
---@field ns? string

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
---@field whole_word? boolean
---@field range? Range

---@class FindMatch
---@field start Pos
---@field stop Pos
---@field text string
---@field captures table<integer, string>

---@class CloseOpts
---@field force? boolean

---@class SaveOpts
---@field force? boolean
---@field path? string
---@field no_hooks? boolean

---@class ReloadOpts
---@field force? boolean

---@class SplitOpts
---@field dir "left"|"right"|"up"|"down"
---@field buf? Buf|integer
---@field focus? boolean
---@field size? integer

---@class ResizeOpts
---@field width? integer
---@field height? integer

---@class MotionOpts
---@field duration? integer animation length in ms (0 to 1000); 0 applies the change at once

---@class UndoNode
---@field seq integer
---@field parent? integer
---@field time integer
---@field current boolean
---@field saved boolean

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
---@return string?
---@return Range?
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
function Buf:undo(count) end
---@param count? integer
function Buf:redo(count) end
function Buf:undo_break() end
---@param seq integer
function Buf:undo_goto(seq) end
function Buf:undo_join() end
---@param callback fun(err: string?, nodes: UndoNode[]?)
function Buf:undo_tree(callback) end
---@return Region[]
function Buf:selection() end
---@return string[]
function Buf:selection_text() end
---@param regions Region[]
function Buf:set_selection(regions) end
---@return LocationEntry[]
function Buf:location_list() end
---@param entries LocationEntry[]
function Buf:set_location_list(entries) end
---@param win? Win|integer
function Buf:show(win) end
---@param opts? CloseOpts
function Buf:close(opts) end
---@param opts? SaveOpts
function Buf:save(opts) end
---@param opts? ReloadOpts
function Buf:reload(opts) end
---@param opts AnnotateOpts
---@return integer id
function Buf:annotate(opts) end
---@param filter? AnnotationFilter
---@return Annotation[]
function Buf:annotations(filter) end
---@param filter { id?: integer, ns?: string, kind?: string }
---@return integer removed
function Buf:unannotate(filter) end
---@param id integer
---@param patch table
function Buf:update_annotation(id, patch) end
---@param ns string
---@param list AnnotationEntryOpts[]
function Buf:set_annotations(ns, list) end
---@param ns string
---@param range Range|TSNode
---@param how string|table highlight group name or style table
---@param opts? { priority?: integer }
---@return integer id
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
---Shows `top` until the cursor moves, then the window follows the cursor again.
---@param top integer
---@param left integer
---@param motion? MotionOpts replaces `appearance.scroll_duration` for this scroll
function Win:set_scroll(top, left, motion) end
---@return integer first
---@return integer last
function Win:visible_range() end
---@param pos Pos
---@return { row: integer, col: integer }?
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
function Win:focus() end
function Win:close() end
---@param dir "left"|"right"|"up"|"down"
function Win:move(dir) end
---@param other? Win|integer
function Win:exchange(other) end
---@param opts ResizeOpts
---@param motion? MotionOpts replaces `appearance.split_duration` for this resize
function Win:resize(opts, motion) end

---@class FloatOpts
---@field title? string
---@field lines string[]
---@field row? integer top screen row, 1-based like `Win:screen_pos`; centered when omitted
---@field col? integer left screen column, 0-based; centered when omitted
---@field width? integer outer width including the border (at least 3); fits the lines when omitted
---@field height? integer outer height including the border (at least 3); fits the lines when omitted
---@field focus? boolean takes Esc (close) and j/k/PageUp/PageDown (scroll); default true

---Several floats can be open at once; later ones draw on top.
---@class Float
local Float = {}
---@return boolean false once closed by the plugin or by Esc
function Float:is_valid() end
function Float:close() end
---Changes only the fields given, so a float can move without resending its lines.
---@param opts FloatOpts|{ lines?: string[] }
function Float:update(opts) end

---@class JobOpts
---@field cwd? string
---@field env? table<string, string>
---@field on_stdout? fun(lines: string[])
---@field on_stderr? fun(lines: string[])
---@field on_exit? fun(code: integer)

---@class JobStartOpts: JobOpts
---@field cmd string
---@field args? string[]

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

---@class AnimFrame
---@field id integer
local AnimFrame = {}
---@return boolean cancelled false when the callback already ran
function AnimFrame:cancel() end
---@return boolean
function AnimFrame:is_valid() end

---@class KeyCapture
local KeyCapture = {}
---@return boolean cancelled false when a key already arrived or it was cancelled before
function KeyCapture:cancel() end
---@return boolean true until a key arrives or the capture is cancelled
function KeyCapture:is_valid() end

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

---@class RegisterValue
---@field text string
---@field kind RangeKind|"position"

---@class RegisterEntry: RegisterValue
---@field name string

---@class NotifyOpts
---@field title? string
---@field timeout_ms? integer how long the notification stays; replaces the default lifetime
---@field id? string a notification with the same id replaces the earlier one

---@class EventHandlerOpts
---@field priority? integer
---@field buf? Buf|integer
---@field win? Win|integer
---@field pattern? string
---@field filetype? string
---@field kind? string
---@field name? string
---@field mode? Mode
---@field source? string
---@field group? string
---@field once? boolean

---@class ActionSpec
---@field id string
---@field run fun(ctx: table)
---@field desc? string
---@field args? table
---@field keys? { modes: string|string[], keys: string, kind?: string }[]
---@field command? { name: string, complete?: "file"|"dir"|"path"|"int"|"range"|"word"|"bool"|"color" }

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
---@field range Range
---@field severity 1|2|3|4|"error"|"warning"|"warn"|"info"|"hint"
---@field message string
---@field source? string
---@field code? string|integer
---@field related? table

---@class DiagnosticEntry
---@field buf integer
---@field id? integer
---@field ns? string
---@field range Range
---@field severity integer
---@field message string
---@field source? string
---@field code? string|integer
---@field related? table

---@class LspClient
---@field id integer
---@field name string
---@field language string
---@field root? string
---@field capabilities string[]
---@field state string
---@field encoding string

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
---@field place? "left"|"right" default "left"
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
---@field complete? string[]|fun(text: string): string[]? candidates for Tab

---@class SelectOpts
---@field prompt? string
---@field format? fun(item: any): string|number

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
---@field name? string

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
---@field cancel fun(reason?: string): boolean
---@field cancelled boolean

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
---@field cancel fun(reason?: string): boolean
---@field cancelled boolean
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
---@field cancelled boolean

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
---@field win? Win
---@field buf Buf
---@field row integer
---@field col integer

---@class CursorHoldEvent: EventBase
---@field buf Buf
---@field win Win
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
---@field cancel fun(reason?: string): boolean
---@field cancelled boolean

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
---@field lang? string

---@class LspServerEvent: EventBase
---@field language string
---@field server_name string

---@class TextYankEvent: EventBase
---@field buf Buf
---@field kind RangeKind
---@field range? Range
---@field text string

---@class LspProgressEvent: LspServerEvent
---@field token string
---@field title string
---@field message? string
---@field percentage? integer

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
---| "TextYank"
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

---@class OptionTarget
---@field scope? "global"|"buf"|"win"
---@field buf? Buf|integer
---@field win? Win|integer

---@class OptionListOpts
---@field scope? "global"|"buf"|"win"
---@field prefix? string
---@field owner? string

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
---@field no_newline boolean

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
