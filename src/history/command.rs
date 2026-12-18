//! In-memory command/search history with prefix-based navigation
//! (typing "o" then Up finds "open file").

/// Command history with prefix matching support
#[derive(Debug, Clone)]
pub(crate) struct CommandHistory {
    /// Stored history items (oldest first)
    items: Vec<String>,
    /// Maximum number of items to store
    max_size: usize,
    /// Current position during navigation (None = at "present"/new input)
    history_index: Option<usize>,
    /// The original input line before navigation started
    /// Used for prefix matching and restoring when returning to present
    original_line: Option<String>,
}

impl Default for CommandHistory {
    fn default() -> Self {
        Self::new(100)
    }
}

impl CommandHistory {
    /// Create a new command history with the specified maximum size
    #[must_use]
    pub(super) const fn new(max_size: usize) -> Self {
        Self {
            items: Vec::new(),
            max_size,
            history_index: None,
            original_line: None,
        }
    }

    pub(crate) fn last(&self) -> Option<&str> {
        self.items.last().map(String::as_str)
    }

    /// Add a command to history; skips empty/consecutive-duplicate commands
    /// and resets navigation state.
    pub(crate) fn add(&mut self, command: String) {
        // Skip empty commands
        if command.is_empty() {
            return;
        }

        // Skip consecutive duplicates
        if self.items.last() == Some(&command) {
            self.reset_navigation();
            return;
        }

        // Add to history
        self.items.push(command);

        // Trim to max size
        if self.items.len() > self.max_size {
            self.items.remove(0);
        }

        // Reset navigation state
        self.reset_navigation();
    }

    /// Start navigation (if not already started), capturing the current input
    /// line before the first prev/next call.
    pub(crate) fn start_navigation(&mut self, current_line: String) {
        if self.original_line.is_none() {
            self.original_line = Some(current_line);
        }
    }

    /// Navigate to the previous (older) matching history entry, or None if no match found.
    pub(crate) fn prev_match(&mut self) -> Option<&str> {
        if self.items.is_empty() {
            return None;
        }

        let prefix = self.original_line.as_deref().unwrap_or("");

        // Determine starting position for search
        let start = match self.history_index {
            Some(idx) if idx > 0 => idx - 1,
            Some(_) => return None, // Already at oldest
            None => self.items.len() - 1,
        };

        // Search backwards for matching entry
        for i in (0..=start).rev() {
            if self.items[i].starts_with(prefix) {
                self.history_index = Some(i);
                return Some(&self.items[i]);
            }
        }

        None
    }

    /// Navigate to the next (newer) matching history entry, or the original
    /// line if returning to present.
    pub(crate) fn next_match(&mut self) -> Option<&str> {
        let idx = self.history_index?;

        let prefix = self.original_line.as_deref().unwrap_or("");

        // Search forwards for matching entry
        for i in (idx + 1)..self.items.len() {
            if self.items[i].starts_with(prefix) {
                self.history_index = Some(i);
                return Some(&self.items[i]);
            }
        }

        // No more matches - return to original line
        self.history_index = None;
        self.original_line.as_deref()
    }

    /// Reset navigation state, clearing `history_index` and `original_line` but keeping items.
    pub(crate) fn reset_navigation(&mut self) {
        self.history_index = None;
        self.original_line = None;
    }

    #[cfg(test)]
    /// Get the number of items in history
    #[must_use]
    pub(super) const fn len(&self) -> usize {
        self.items.len()
    }

    #[cfg(test)]
    /// Check if history is empty
    #[must_use]
    pub(super) const fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}
