use super::ops::{ContentKind, CursorCause, Edit, EditSession, EditSource};
use super::runtime::REGISTERS_STATE_KEY;
use super::Document;
use crate::annotations::kind::Kind;
use crate::annotations::presentation::{Adornment, FaceRef, Placement, Presentation};
use crate::annotations::{Anchor, Annotation, AnnotationId, AnnotationOwner, Stickiness};
use crate::character::Character;
use crate::clipboard::{Clip, ClipboardRing};
use crate::document::buffer::api::BufferView;
use crate::error::{ErrorType, RiftError};
use crate::register::{ListedRegister, NamedRegisters, Register};
use crate::wrap::RangeKind;

const ENTRY: &str = "register.entry";

#[derive(Debug, Clone)]
pub(super) struct RegisterRow {
    id: AnnotationId,
    saved: ListedRegister,
    added: bool,
}

impl RegisterRow {
    fn start(&self, doc: &Document) -> Option<usize> {
        let Anchor::Point(marker) = doc.annotations.get(self.id)?.anchor else {
            return None;
        };
        Some(doc.buffer.byte_to_char(marker.offset))
    }
}

impl ListedRegister {
    fn kind(&self) -> RangeKind {
        self.clip.as_ref().map_or(RangeKind::Charwise, Clip::kind)
    }

    fn body(&self) -> &[Character] {
        let Some(clip) = &self.clip else { return &[] };
        let text = clip.text();
        if clip.kind() == RangeKind::Linewise {
            text.strip_suffix(&[Character::Newline]).unwrap_or(text)
        } else {
            text
        }
    }

    fn change(
        &self,
        clip: Option<Clip>,
        named: &NamedRegisters,
        ring: &ClipboardRing,
    ) -> Result<Self, String> {
        let name = self.register.name();
        let system;
        let current = match self.register {
            Register::Named(slot) => named.get(slot),
            Register::Numbered(index) => ring.get(usize::from(index)),
            Register::System => {
                system = crate::clipboard::read_system_clip()?;
                system.as_ref()
            }
            _ => return Err(format!("Register {name} is read-only")),
        };
        if current != self.clip.as_ref() {
            return Err(format!(
                "Register {name} changed since opening :reg; reload with :e!"
            ));
        }
        Ok(Self {
            register: self.register,
            clip,
        })
    }

    fn label(&self, byte: usize) -> Annotation {
        let kind = match (self.register, self.kind()) {
            (Register::Mark(_), _) => 'p',
            (_, RangeKind::Charwise) => 'c',
            (_, RangeKind::Linewise) => 'l',
            (_, RangeKind::Blockwise) => 'b',
        };
        let name = self.register.name();
        let access = match self.register {
            Register::Named(_) | Register::Numbered(_) | Register::System => ' ',
            _ => 'r',
        };
        let prefix = format!("\"{name} {kind} {access}  ");
        let label = Adornment::new(prefix, Placement::Leading).with_face(FaceRef::new("diag.info"));
        Annotation::new(
            Kind::new(ENTRY),
            Anchor::point(byte),
            AnnotationOwner::System,
        )
        .with_stickiness(Stickiness::Persist)
        .with_presentation(Presentation::default().with_adornment(label))
    }
}

impl Document {
    pub(crate) fn populate_registers_buffer(&mut self, registers: Vec<ListedRegister>) {
        let mut text = Vec::with_capacity(registers.iter().map(|r| r.body().len() + 1).sum());
        let mut entries = Vec::with_capacity(registers.len());
        self.annotations.clear_by_kind_prefix(ENTRY);
        for register in registers {
            if !entries.is_empty() {
                text.push(Character::Newline);
            }
            let start = text.len();
            text.extend_from_slice(register.body());
            entries.push((start, register));
        }
        self.replace_content(text, ContentKind::Render);
        let entries = entries
            .into_iter()
            .map(|(start, entry)| {
                let id = self.annotate(entry.label(self.buffer.char_to_byte(start)));
                RegisterRow {
                    id,
                    saved: entry,
                    added: false,
                }
            })
            .collect();
        self.state.try_get_mut(REGISTERS_STATE_KEY).unwrap().entries = entries;
        self.history.mark_saved();
    }

    pub(crate) fn is_unfiltered_registers(&self) -> bool {
        self.state
            .try_get(REGISTERS_STATE_KEY)
            .is_some_and(|state| state.filter.is_none())
    }

    pub(crate) fn open_register_row(
        &mut self,
        named: &NamedRegisters,
        above: bool,
    ) -> Result<(), RiftError> {
        let state = self.state.try_get_mut(REGISTERS_STATE_KEY).unwrap();
        state.entries.retain(|row| {
            !row.added || row.saved.clip.is_some() || self.annotations.get(row.id).is_some()
        });
        let state = self.state.try_get(REGISTERS_STATE_KEY).unwrap();
        let mut occupied = [false; 26];
        let mut current = None;
        let mut following = None;
        for (index, row) in state.entries.iter().enumerate() {
            if let Register::Named(slot) = row.saved.register {
                occupied[usize::from(slot)] = true;
            }
            let Some(start) = row.start(self) else {
                continue;
            };
            if start <= self.buffer.cursor() {
                current = Some((index, start, row.id));
            } else if following.is_none() {
                following = Some((index, start, row.id));
            }
        }
        let slot = (0..26)
            .find(|&slot| !occupied[usize::from(slot)] && named.get(slot).is_none())
            .ok_or_else(|| {
                RiftError::warning(
                    ErrorType::Execution,
                    "REGISTERS_FULL",
                    "All named registers are in use",
                )
            })?;
        let before = if above { current } else { following };
        let (index, at) = before.map_or(
            (state.entries.len(), self.buffer.len()),
            |(index, start, _)| (index, start),
        );
        self.write()?.start_edit_session(EditSession::Insert);
        self.edit(Edit::insert(at, '\n'), EditSource::User)?;
        let start = if let Some((_, _, id)) = before {
            let shifted = self.buffer.char_to_byte(at + 1);
            self.annotations
                .update(id, |a| a.anchor = Anchor::point(shifted));
            at
        } else {
            at + 1
        };
        let saved = ListedRegister {
            register: Register::Named(slot),
            clip: None,
        };
        let id = self.annotate(saved.label(self.buffer.char_to_byte(start)));
        self.state
            .try_get_mut(REGISTERS_STATE_KEY)
            .unwrap()
            .entries
            .insert(
                index,
                RegisterRow {
                    id,
                    saved,
                    added: true,
                },
            );
        self.set_cursor(start, CursorCause::Programmatic)
    }

    pub(crate) fn register_changes(
        &self,
        named: &NamedRegisters,
        ring: &ClipboardRing,
    ) -> Result<Vec<ListedRegister>, String> {
        let state = self.state.try_get(REGISTERS_STATE_KEY).unwrap();
        let mut changes = Vec::new();
        let mut next = None;
        for row in state.entries.iter().rev() {
            let entry = &row.saved;
            let Some(start) = row.start(self) else {
                if !row.added {
                    return Err("Missing register label; undo the edit or reload with :e!".into());
                }
                if entry.clip.is_some() {
                    changes.push(entry.change(None, named, ring)?);
                }
                continue;
            };
            let end = match next {
                None => self.buffer.len(),
                Some(pos) if pos == start => start,
                Some(pos) if self.buffer.char_at(pos - 1) == Some(Character::Newline) => pos - 1,
                Some(pos) if pos == self.buffer.len() => pos,
                Some(_) => {
                    return Err(
                        "Keep a newline between registers; undo the join before saving".into(),
                    )
                }
            };
            next = Some(start);
            let body = entry.body();
            if end - start != body.len() || !self.buffer.chars(start..end).eq(body.iter().copied())
            {
                let clip = (start != end).then(|| {
                    let mut text: Vec<_> = self.buffer.chars(start..end).collect();
                    if entry.kind() == RangeKind::Linewise {
                        text.push(Character::Newline);
                    }
                    Clip::new(text, entry.kind())
                });
                changes.push(entry.change(clip, named, ring)?);
            }
        }
        if next.unwrap_or(self.buffer.len()) != 0 {
            return Err("No register selected; use :reg followed by a register name".into());
        }
        Ok(changes)
    }

    pub(crate) fn register_edit_saved(&mut self, change: ListedRegister) {
        let state = self.state.try_get_mut(REGISTERS_STATE_KEY).unwrap();
        let row = state
            .entries
            .iter_mut()
            .find(|row| row.saved.register == change.register)
            .unwrap();
        row.saved = change;
    }

    pub(crate) fn register_local_clip(&self) -> Option<&Clip> {
        self.state.try_get(REGISTERS_STATE_KEY)?.local_clip.as_ref()
    }

    pub(crate) fn set_register_local_clip(&mut self, clip: Clip) {
        self.state
            .try_get_mut(REGISTERS_STATE_KEY)
            .unwrap()
            .local_clip = Some(clip);
    }
}
