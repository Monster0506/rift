use super::jobs::FileGoto;
use super::Editor;
use crate::annotations::marker::Marker;
use crate::buffer::api::BufferView;
use crate::character::Character;
use crate::document::runtime::{BufferKindId, DocumentHandle};
use crate::document::{Document, DocumentId};
use crate::notification::NotificationType;
use crate::register::persist::{read_slot, save_slot};
use crate::term::TerminalBackend;
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

const PREVIOUS: char = '\'';

#[derive(Default)]
pub(super) struct Marks {
    targets: BTreeMap<char, Target>,
    directory: Option<PathBuf>,
}

enum Target {
    Open(DocumentId),
    File(FileMark),
}

#[derive(serde::Serialize, serde::Deserialize)]
struct FileMark {
    path: PathBuf,
    line: usize,
    column: usize,
}

fn file_path(doc: &Document) -> Option<&Path> {
    (doc.buffer_kind_id() == BufferKindId::FILE)
        .then(|| doc.path())
        .flatten()
}

fn position(doc: &Document, marker: Marker) -> (usize, usize) {
    let buf = doc.buffer();
    let offset = buf.byte_to_char(marker.offset.min(buf.byte_len()));
    let line = buf.line_index.get_line_at(offset);
    (line, offset - buf.line_start(line))
}

fn destination(doc: &Document, line: usize, column: Option<usize>) -> usize {
    let buf = doc.buffer();
    let line = line.min(buf.last_real_line());
    let start = buf.line_start(line);
    let end = buf.line_index.get_end(line, buf.len()).unwrap_or(start);
    if let Some(column) = column {
        return start + column.min(end.saturating_sub(start + 1));
    }
    start
        + buf
            .chars(start..end)
            .position(|ch| !matches!(ch, Character::Unicode(' ') | Character::Tab))
            .unwrap_or(0)
}

fn tracked_position(doc: &Document, name: char) -> Option<(usize, usize)> {
    let (_, marker) = doc.marks.iter().find(|(key, _)| *key == name)?;
    Some(position(doc, *marker))
}

impl<T: TerminalBackend> Editor<T> {
    pub(super) fn load_marks(&mut self, directory: PathBuf) {
        let directory = self.marks.directory.insert(directory);
        let files = match std::fs::read_dir(directory.as_path()) {
            Ok(files) => files,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => {
                let message = format!("Could not read {}: {error}", directory.display());
                self.notify(NotificationType::Warning, message);
                return;
            }
        };
        for entry in files {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    self.notify(
                        NotificationType::Warning,
                        format!("Could not read mark: {error}"),
                    );
                    continue;
                }
            };
            let filename = entry.file_name();
            let [name @ b'A'..=b'Z', b'.', b'v', b'1'] = filename.as_encoded_bytes() else {
                continue;
            };
            let name = char::from(*name);
            match read_slot::<FileMark>(&entry.path()) {
                Ok(mark) => {
                    self.marks.targets.insert(name, Target::File(mark));
                }
                Err(error) => self.notify(
                    NotificationType::Warning,
                    format!("Could not read mark {name}: {error}"),
                ),
            }
        }
        self.attach_file_marks(self.active_document_id());
        self.registers.revision += 1;
    }

    pub(super) fn attach_file_marks(&mut self, id: DocumentId) {
        let Some(doc) = self.document_manager.get_document_mut(id) else {
            return;
        };
        for (&name, target) in &mut self.marks.targets {
            let Target::File(mark) = target else { continue };
            if file_path(doc) != Some(mark.path.as_path()) {
                continue;
            }
            let offset = destination(doc, mark.line, Some(mark.column));
            let marker = Marker::right(doc.buffer().char_to_byte(offset));
            doc.marks.push((name, marker));
            *target = Target::Open(id);
            self.registers.revision += 1;
        }
    }

    pub(super) fn detach_marks(&mut self, id: DocumentId) {
        let Some(doc) = self.document_manager.get_document(id) else {
            return;
        };
        for &(name, marker) in &doc.marks {
            if let Some(path) = file_path(doc) {
                let (line, column) = position(doc, marker);
                self.marks.targets.insert(
                    name,
                    Target::File(FileMark {
                        path: path.to_owned(),
                        line,
                        column,
                    }),
                );
            } else {
                self.marks.targets.remove(&name);
            }
            self.registers.revision += 1;
        }
    }

    fn persist_mark(
        directory: Option<&Path>,
        name: char,
        path: Option<&Path>,
        point: Option<(usize, usize)>,
    ) -> Result<(), String> {
        let Some(dir) = directory else {
            return Ok(());
        };
        let mark = path.zip(point).map(|(path, (line, column))| FileMark {
            path: path.to_owned(),
            line,
            column,
        });
        save_slot(dir, name, mark).map_err(|error| format!("Could not save mark {name}: {error}"))
    }

    fn store_mark(&mut self, name: char, id: DocumentId) {
        let Some(doc) = self.document_manager.get_document(id) else {
            return;
        };
        if let Err(message) = Self::persist_mark(
            self.marks.directory.as_deref(),
            name,
            file_path(doc),
            tracked_position(doc, name),
        ) {
            self.notify(NotificationType::Warning, message);
        }
    }

    pub(super) fn save_mark_edit(
        &mut self,
        name: char,
        point: Option<(usize, usize)>,
    ) -> Result<(), String> {
        let directory = self.marks.directory.as_deref();
        match self.marks.targets.get_mut(&name).unwrap() {
            Target::Open(id) => {
                let doc = self.document_manager.get_document_mut(*id).unwrap();
                let marker = point.map(|(line, column)| {
                    let offset = destination(doc, line, Some(column));
                    Marker::right(doc.buffer().char_to_byte(offset))
                });
                Self::persist_mark(
                    directory,
                    name,
                    file_path(doc),
                    marker.map(|m| position(doc, m)),
                )?;
                if let Some(marker) = marker {
                    let (_, current) = doc.marks.iter_mut().find(|(key, _)| *key == name).unwrap();
                    *current = marker;
                } else {
                    doc.marks.retain(|(key, _)| *key != name);
                }
            }
            Target::File(mark) => {
                Self::persist_mark(directory, name, Some(&mark.path), point)?;
                if let Some((line, column)) = point {
                    mark.line = line;
                    mark.column = column;
                }
            }
        }
        if point.is_none() {
            self.marks.targets.remove(&name);
        }
        Ok(())
    }

    pub(super) fn save_file_marks(&mut self, id: DocumentId) {
        let Some(doc) = self.document_manager.get_document(id) else {
            return;
        };
        if doc.marks.is_empty() {
            return;
        }
        let names: Vec<_> = doc
            .marks
            .iter()
            .map(|&(name, _)| name)
            .filter(char::is_ascii_uppercase)
            .collect();
        for name in names {
            self.store_mark(name, id);
        }
        self.registers.revision += 1;
    }

    fn remember_position(&mut self, name: char, id: DocumentId, marker: Marker) {
        if let Some(Target::Open(old)) = self.marks.targets.insert(name, Target::Open(id)) {
            if let Some(doc) = self.document_manager.get_document_mut(old) {
                doc.marks.retain(|(key, _)| *key != name);
            }
        }
        if let Some(doc) = self.document_manager.get_document_mut(id) {
            doc.marks.push((name, marker));
        }
    }

    pub(super) fn set_mark(&mut self, name: char) {
        let id = self.active_document_id();
        if self.document_manager.is_private(id) || self.active_document().is_registers() {
            self.notify(
                NotificationType::Warning,
                "Cannot set a mark in this buffer",
            );
            return;
        }
        let buf = self.active_document().buffer();
        let marker = Marker::right(buf.char_to_byte(buf.cursor()));
        self.remember_position(name, id, marker);
        self.store_mark(name, id);
        self.registers.revision += 1;
    }

    pub(super) fn jump_to_previous_mark(&mut self) {
        self.jump_to_mark(PREVIOUS, true);
    }

    pub(super) fn jump_to_mark(&mut self, name: char, exact: bool) {
        let source = self.active_document_id();
        let buf = self.active_document().buffer();
        let origin = Marker::right(buf.char_to_byte(buf.cursor()));
        let (result, line, col) = match self.marks.targets.get(&name) {
            Some(Target::Open(id)) => {
                let id = *id;
                let Some((line, col)) = self
                    .document_manager
                    .get_document(id)
                    .and_then(|doc| tracked_position(doc, name))
                else {
                    return;
                };
                (self.focus_document(id).map(|()| id), line, col)
            }
            Some(Target::File(mark)) => {
                if !mark.path.is_file() {
                    self.notify(
                        NotificationType::Error,
                        format!("Mark {name}: file not found: {}", mark.path.display()),
                    );
                    return;
                }
                let (line, column) = (mark.line, mark.column);
                let path = mark.path.to_string_lossy().into_owned();
                (self.open_file(Some(path), false), line, column)
            }
            None => {
                let message = if name == PREVIOUS {
                    "No previous mark jump".to_owned()
                } else {
                    format!("Mark {name} is not set")
                };
                self.notify(NotificationType::Warning, message);
                return;
            }
        };
        let id = match result {
            Ok(id) => id,
            Err(error) => {
                self.notify_error(error);
                return;
            }
        };
        let Some(handle) = self.document_manager.get_document(id).map(Document::handle) else {
            return;
        };
        if self.document_manager.get_document(source).is_some() {
            self.remember_position(PREVIOUS, source, origin);
        }
        let column = exact.then_some(col);
        if !self.defer_file_load_goto(handle, FileGoto::Mark { line, column }) {
            self.place_mark_jump(handle, line, column);
        }
    }

    pub(super) fn place_mark_jump(
        &mut self,
        handle: DocumentHandle,
        line: usize,
        column: Option<usize>,
    ) {
        let Some(doc) = self.document_manager.get_document_by_handle_mut(handle) else {
            return;
        };
        let offset = destination(doc, line, column);
        let _ = doc.set_cursor(offset, crate::document::ops::CursorCause::Programmatic);
    }

    pub(super) fn mark_entries(&self) -> impl Iterator<Item = (char, String)> + '_ {
        self.marks
            .targets
            .range('A'..='Z')
            .filter_map(|(&name, target)| self.mark_text(name, target).map(|text| (name, text)))
    }

    pub(super) fn current_mark_text(&self, name: char) -> Option<String> {
        self.mark_text(name, self.marks.targets.get(&name)?)
    }

    fn mark_text(&self, name: char, target: &Target) -> Option<String> {
        let (path, line, column) = match target {
            Target::Open(id) => {
                let doc = self.document_manager.get_document(*id)?;
                let (line, col) = tracked_position(doc, name)?;
                let path = file_path(doc).map_or_else(|| doc.display_name(), Path::to_string_lossy);
                (path, line, col)
            }
            Target::File(mark) => (mark.path.to_string_lossy(), mark.line, mark.column),
        };
        Some(format!(
            "{path}:{}:{}",
            line.saturating_add(1),
            column.saturating_add(1)
        ))
    }

    pub(super) fn registers_revision(&self) -> u64 {
        if self.marks.targets.is_empty() {
            return self.registers.revision;
        }
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.registers.revision.hash(&mut hash);
        for (&name, target) in &self.marks.targets {
            if let Target::Open(id) = target {
                if name != PREVIOUS {
                    self.document_manager
                        .get_document(*id)
                        .map(Document::version)
                        .hash(&mut hash);
                }
            }
        }
        hash.finish()
    }
}
