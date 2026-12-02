use super::Editor;
use crate::document::manager::{DocumentDraft, Placement};
use crate::document::{Document, DocumentId};
use crate::error::RiftError;
use crate::plugin::PluginMutation;
use crate::term::{TerminalBackend, TerminalSpec};

impl<T: TerminalBackend> Editor<T> {
    pub(super) fn apply_terminal_mutation(&mut self, mutation: PluginMutation) {
        match mutation {
            PluginMutation::OpenTerminal { id, spec } => self.open_plugin_terminal(id, spec),
            PluginMutation::TermInput { buf, data } => {
                if let Some(terminal) = self
                    .document_manager
                    .get_document_mut(buf)
                    .and_then(Document::terminal_mut)
                {
                    terminal.write(&data);
                }
            }
            _ => self.report_misrouted(),
        }
    }

    fn open_plugin_terminal(&mut self, id: DocumentId, spec: TerminalSpec) {
        let Some(reservation) = self.claim_buffer_creation(id) else {
            return;
        };
        if let Err(error) = self.create_plugin_terminal(reservation, spec) {
            self.plugin_creation_failed(id, error);
        }
    }

    fn create_plugin_terminal(
        &mut self,
        reservation: crate::document::manager::CreationReservation,
        spec: TerminalSpec,
    ) -> Result<(), RiftError> {
        let (rows, cols) = self.terminal_dims(None)?;
        let (mut document, rx) = Document::new_terminal(reservation.id(), rows, cols, spec)?;
        document.set_handle(reservation.handle());
        let draft = DocumentDraft::new(reservation, document)?;
        let id = self.insert_buffer(draft, Placement::Background);
        self.announce_buffer(id);
        self.start_terminal_job(id, rx);
        Ok(())
    }
}
