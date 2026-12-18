use super::super::Editor;
use crate::character::Character;
use crate::register::ListedRegister;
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

    pub(in crate::editor) fn text_registers(&self) -> impl Iterator<Item = (char, &str)> {
        [
            ('.', Some(self.registers.last_inserted.as_str())),
            (':', self.state.command_history.last()),
            ('/', self.state.last_search_query.as_deref()),
        ]
        .into_iter()
        .filter_map(|(name, text)| Some((name, text.filter(|s| !s.is_empty())?)))
    }

    fn listed_registers(&self, filter: Option<&str>) -> Vec<ListedRegister> {
        let wanted = |name: char| filter.is_none_or(|names| names.contains(name));
        let clips = ('0'..='9')
            .zip(self.clipboard_ring.entries())
            .chain(self.registers.named.iter())
            .filter(|(name, _)| wanted(*name))
            .map(|(name, clip)| {
                ListedRegister::new(name, clip.kind(), clip.text().iter().copied())
            });
        let text = self
            .text_registers()
            .filter(|(name, _)| wanted(*name))
            .map(|(name, text)| {
                ListedRegister::new(name, RangeKind::Charwise, text.chars().map(Character::from))
            });
        clips.chain(text).collect()
    }

    pub(in crate::editor) fn open_registers(&mut self, filter: Option<String>) {
        if let Some(id) = self.document_manager.find_registers_doc_id() {
            if let Some(doc) = self.document_manager.get_document_mut(id) {
                doc.set_registers_filter(filter);
            }
            self.refresh_registers_buffer(id);
            if let Err(error) = self.focus_document(id) {
                self.notify_error(error);
            }
            return;
        }
        let id = self.document_manager.next_id();
        let mut doc = match crate::document::Document::new_registers(id, filter) {
            Ok(doc) => doc,
            Err(error) => {
                self.notify_error(error);
                return;
            }
        };
        let listed = self.listed_registers(doc.registers_filter().as_deref());
        doc.populate_registers_buffer(&listed);
        self.open_buffer(doc, crate::document::manager::Placement::Background);
        if let Err(error) = self.focus_document(id) {
            self.notify_error(error);
        }
    }

    pub(in crate::editor) fn refresh_registers_buffer(&mut self, id: crate::document::DocumentId) {
        let Some(filter) = self
            .document_manager
            .get_document(id)
            .map(crate::document::Document::registers_filter)
        else {
            return;
        };
        let listed = self.listed_registers(filter.as_deref());
        if let Some(doc) = self.document_manager.get_document_mut(id) {
            let cursor = doc.buffer().cursor();
            doc.populate_registers_buffer(&listed);
            let len = doc.buffer().len();
            let _ = doc.set_cursor(
                cursor.min(len.saturating_sub(1)),
                crate::document::ops::CursorCause::Programmatic,
            );
        }
        self.clamp_normal_cursor();
    }

    pub(in crate::editor) fn refresh_registers_buffer_if_open(&mut self) {
        let Some(id) = self.document_manager.find_registers_doc_id() else {
            return;
        };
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
