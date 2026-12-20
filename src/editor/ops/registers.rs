use super::super::Editor;
use crate::character::Character;
use crate::clipboard::Clip;
use crate::document::runtime::SaveResult;
use crate::document::DocumentId;
use crate::notification::NotificationType;
use crate::register::{ListedRegister, Register, RegisterChange};
use crate::term::TerminalBackend;
use crate::wrap::RangeKind;

impl<T: TerminalBackend> Editor<T> {
    pub(in crate::editor) fn load_named_registers(&mut self, dir: std::path::PathBuf) {
        self.registers.named = crate::register::NamedRegisters::load(dir, |message| {
            self.notify(crate::notification::NotificationType::Warning, message);
        });
        self.registers.revision += 1;
    }

    pub(in crate::editor) fn set_named_register(
        &mut self,
        slot: u8,
        clip: Option<crate::clipboard::Clip>,
    ) {
        if let Err(err) = self.registers.named.set(slot, clip) {
            let name = crate::register::Register::Named(slot).name();
            self.notify(
                crate::notification::NotificationType::Warning,
                format!("Could not save register {name}: {err}"),
            );
        }
        self.registers.revision += 1;
    }

    pub(in crate::editor) fn set_system_clipboard(&mut self, text: String) {
        if crate::clipboard::write_system_clipboard_text(text) {
            self.registers.revision += 1;
        } else {
            self.notify(NotificationType::Error, "System clipboard write failed");
        }
    }

    pub(in crate::editor) fn text_registers(&self) -> impl Iterator<Item = (char, &str)> {
        [
            ('.', Some(self.registers.last_inserted.as_str())),
            (':', self.state.command_history.last()),
            ('/', self.state.last_search_query.as_deref()),
        ]
        .into_iter()
        .filter_map(|(name, text)| Some((name, text.filter(|s| !s.is_empty())?)))
    }

    fn listed_registers(&mut self, filter: Option<&str>) -> Option<Vec<ListedRegister>> {
        let wanted = |name: char| {
            filter.is_none_or(|names| names.contains(name) || (name == '0' && names.contains('"')))
        };
        let system = if wanted('+') {
            match crate::clipboard::read_system_clip() {
                Ok(clip) if clip.is_some() || filter.is_some() => Some(ListedRegister {
                    register: Register::System,
                    clip,
                }),
                Err(message) if filter.is_some() => {
                    self.notify(NotificationType::Error, message);
                    return None;
                }
                _ => None,
            }
        } else {
            None
        };
        self.registers.listed_revision = self.registers_revision();
        let ring = (0..10)
            .zip(self.clipboard_ring.entries())
            .filter_map(|(index, clip)| {
                let register = Register::Numbered(index);
                wanted(register.name()).then(|| ListedRegister {
                    register,
                    clip: Some(clip.clone()),
                })
            });
        let named = (0..26).filter_map(|slot| {
            let register = Register::Named(slot);
            let clip = self.registers.named.get(slot);
            (wanted(register.name()) && (clip.is_some() || filter.is_some())).then(|| {
                ListedRegister {
                    register,
                    clip: clip.cloned(),
                }
            })
        });
        let text_entry = |register, text: &str| ListedRegister {
            register,
            clip: Some(Clip::new(
                text.chars().map(Character::from).collect(),
                RangeKind::Charwise,
            )),
        };
        let marks = self
            .mark_entries()
            .filter(|(name, _)| wanted(*name))
            .map(|(name, text)| text_entry(Register::Mark(name), &text));
        let text = self
            .text_registers()
            .filter(|(name, _)| wanted(*name))
            .map(|(name, text)| text_entry(Register::from_char(name).unwrap(), text));
        Some(
            ring.chain(named)
                .chain(marks)
                .chain(text)
                .chain(system)
                .collect(),
        )
    }

    pub(in crate::editor) fn open_registers(&mut self, filter: Option<String>) {
        let id = if let Some(id) = self.document_manager.find_registers_doc_id() {
            if self
                .document_manager
                .get_document(id)
                .is_some_and(|doc| doc.is_dirty() || doc.has_pending_edits())
            {
                self.notify(
                    NotificationType::Warning,
                    "Save register edits with :w or discard them with :e!".to_string(),
                );
            } else if !self.load_registers_buffer(id, filter) {
                return;
            }
            id
        } else {
            let Some(listed) = self.listed_registers(filter.as_deref()) else {
                return;
            };
            let id = self.document_manager.next_id();
            let mut doc = match crate::document::Document::new_registers(id, filter) {
                Ok(doc) => doc,
                Err(error) => {
                    self.notify_error(error);
                    return;
                }
            };
            doc.populate_registers_buffer(listed);
            self.open_buffer(doc, crate::document::manager::Placement::Background);
            id
        };
        if let Err(error) = self.focus_document(id) {
            self.notify_error(error);
        }
    }

    pub(super) fn save_registers(&mut self, id: DocumentId) -> SaveResult {
        let Some(doc) = self.document_manager.get_document_mut(id) else {
            return SaveResult::Failed;
        };
        doc.checkpoint_edit_session();
        let doc = self.document_manager.get_document(id).unwrap();
        let changes =
            match doc.register_changes(&self.registers.named, &self.clipboard_ring, |name| {
                self.current_mark_text(name)
            }) {
                Ok(changes) => changes,
                Err(message) => {
                    self.notify(NotificationType::Error, message);
                    return SaveResult::Failed;
                }
            };
        let mut ring_changed = false;
        let mut refresh = false;
        for change in changes {
            let change = match change {
                RegisterChange::Mark(name, point) => {
                    if let Err(message) = self.save_mark_edit(name, point) {
                        self.notify(NotificationType::Error, message);
                        return SaveResult::Failed;
                    }
                    self.registers.revision += 1;
                    refresh = true;
                    continue;
                }
                RegisterChange::Text(change) => change,
            };
            refresh |= change.clip.is_none();
            match change.register {
                Register::Named(slot) => {
                    if let Err(err) = self.registers.named.save_edit(slot, change.clip.clone()) {
                        self.notify(
                            NotificationType::Error,
                            format!("Could not save register {}: {err}", change.register.name()),
                        );
                        return SaveResult::Failed;
                    }
                }
                Register::Numbered(index) => {
                    self.clipboard_ring
                        .edit_entry(usize::from(index), change.clip.clone());
                    ring_changed = true;
                }
                Register::System => {
                    let text = change.clip.as_ref().map_or_else(String::new, Clip::to_text);
                    if !crate::clipboard::write_system_clipboard_text(text) {
                        self.notify(NotificationType::Error, "System clipboard write failed");
                        return SaveResult::Failed;
                    }
                    refresh |= change.clip.as_ref().is_some_and(|clip| {
                        clip.kind() == RangeKind::Charwise
                            && clip.text().last() == Some(&Character::Newline)
                    });
                }
                _ => unreachable!(),
            }
            self.registers.revision += 1;
            self.document_manager
                .get_document_mut(id)
                .unwrap()
                .register_edit_saved(change);
        }
        self.document_manager
            .get_document_mut(id)
            .unwrap()
            .history
            .mark_saved();
        self.registers.listed_revision = self.registers_revision();
        if refresh {
            self.refresh_registers_buffer(id);
        }
        if ring_changed {
            self.refresh_clipboard_buffer_if_open();
        }
        SaveResult::Saved
    }

    pub(in crate::editor) fn refresh_registers_buffer(&mut self, id: crate::document::DocumentId) {
        let Some(filter) = self
            .document_manager
            .get_document(id)
            .map(crate::document::Document::registers_filter)
        else {
            return;
        };
        self.load_registers_buffer(id, filter);
    }

    fn load_registers_buffer(&mut self, id: DocumentId, filter: Option<String>) -> bool {
        let Some(listed) = self.listed_registers(filter.as_deref()) else {
            return false;
        };
        if let Some(doc) = self.document_manager.get_document_mut(id) {
            doc.set_registers_filter(filter);
            let cursor = doc.buffer().cursor();
            doc.populate_registers_buffer(listed);
            let len = doc.buffer().len();
            let _ = doc.set_cursor(
                cursor.min(len.saturating_sub(1)),
                crate::document::ops::CursorCause::Programmatic,
            );
        }
        self.clamp_normal_cursor();
        true
    }

    pub(in crate::editor) fn refresh_registers_buffer_if_open(&mut self) {
        let Some(id) = self.document_manager.find_registers_doc_id() else {
            return;
        };
        if self
            .document_manager
            .get_document(id)
            .is_some_and(|doc| doc.is_dirty() || doc.has_pending_edits())
        {
            return;
        }
        self.refresh_registers_buffer(id);
        if self
            .split_tree
            .windows()
            .any(|(_, window)| window.document_id == id)
        {
            self.request_frame();
        }
    }
}
