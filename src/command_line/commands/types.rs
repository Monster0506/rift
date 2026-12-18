#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ParsedCommand {
    Action(crate::action::EditorAction),
    InvalidArgument(&'static str),
    /// Quit command
    Quit {
        bangs: usize,
    },
    /// Set command with option and optional value
    Set {
        option: String,
        value: Option<String>,
        bangs: usize,
    },
    /// Set local command
    SetLocal {
        option: String,
        value: Option<String>,
        bangs: usize,
    },
    /// Write command (save file)
    Write {
        path: Option<String>,
        bangs: usize,
    },
    /// Write and quit command
    WriteQuit {
        path: Option<String>,
        bangs: usize,
    },
    /// Unknown command
    Unknown {
        name: String,
        args: Vec<String>,
    },
    /// Ambiguous command (multiple matches)
    Ambiguous {
        prefix: String,
        matches: Vec<String>,
    },
    /// Notify command
    Notify {
        kind: String,
        message: String,
        bangs: usize,
    },
    /// Redraw the screen
    Redraw {
        bangs: usize,
    },
    /// Reload the plugins
    Reload {
        bangs: usize,
    },
    /// Edit command (open file)
    Edit {
        path: Option<String>,
        bangs: usize,
    },
    /// Switch to next buffer
    BufferNext {
        bangs: usize,
    },
    /// Switch to previous buffer
    BufferPrevious {
        bangs: usize,
    },
    /// Substitute text
    Substitute {
        pattern: String,
        replacement: String,
        flags: String,
        range: Option<String>,
        bangs: usize,
    },
    /// Clear search highlights
    NoHighlight {
        bangs: usize,
    },
    BufferList,
    /// Jump to the buffer at the given 1-based index
    BufferGoto {
        index: usize,
        bangs: usize,
    },
    /// Open the interactive buffer-list split panel
    OpenBufferList {
        bangs: usize,
    },
    /// Delete a buffer by index, or the current one when absent.
    BufferDelete {
        index: Option<usize>,
        bangs: usize,
    },
    /// Undo command (undo last change, optionally with count)
    Undo {
        count: Option<u64>,
        bangs: usize,
    },
    /// Redo command (redo last undone change, optionally with count)
    Redo {
        count: Option<u64>,
        bangs: usize,
    },
    /// Undo goto sequence (jump to specific edit sequence)
    UndoGoto {
        seq: u64,
        bangs: usize,
    },
    /// Create checkpoint at current position
    Checkpoint {
        bangs: usize,
    },
    /// Open undo tree visualization
    UndoTree {
        bangs: usize,
    },
    /// Open file explorer
    File {
        path: Option<String>,
        bangs: usize,
    },
    /// Open terminal
    Terminal {
        cmd: Option<String>,
        bangs: usize,
    },
    /// Generic `git <args>` passthrough escape hatch.
    Git {
        args: String,
        bangs: usize,
    },
    Split {
        subcommand: SplitSubcommand,
        bangs: usize,
    },
    VSplit {
        subcommand: SplitSubcommand,
        bangs: usize,
    },
    /// Open messages log buffer
    Messages {
        /// Show all job events including silent ones
        show_all: bool,
        bangs: usize,
    },
    /// Open clipboard ring index buffer
    Clipboard {
        bangs: usize,
    },
    Registers {
        filter: Option<String>,
        bangs: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SplitSubcommand {
    Current,
    File(String),
    Navigate(crate::split::navigation::Direction),
    Resize(i32),
    /// Move the focused window to the given side.
    Move(crate::split::navigation::Direction),
    /// Swap focused window contents with the previously focused window.
    Exchange,
    /// Focus the previously focused window.
    PreviousWindow,
    /// Make all windows as equal in size as possible.
    Equalize,
}
