use super::ops::ContentKind;
use super::runtime::REGISTERS_STATE_KEY;
use super::Document;
use crate::annotations::kind::Kind;
use crate::annotations::presentation::{Adornment, FaceRef, Placement, Presentation};
use crate::annotations::{Anchor, Annotation, AnnotationOwner, Stickiness};
use crate::character::Character;
use crate::clipboard::{Clip, ClipboardRing};
use crate::document::buffer::api::BufferView;
use crate::register::{ListedRegister, NamedRegisters, Register};
use crate::wrap::RangeKind;

const ENTRY: &str = "register.entry";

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

    fn label(&self, byte: usize) -> Annotation {
        let kind = match self.kind() {
            RangeKind::Charwise => 'c',
            RangeKind::Linewise => 'l',
            RangeKind::Blockwise => 'b',
        };
        let name = self.register.name();
        let prefix = match self.register {
            Register::Named(_) | Register::Numbered(_) => format!("{kind}  \"{name}   "),
            _ => format!("{kind}  \"{name}   [read-only] "),
        };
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
                (id, entry)
            })
            .collect();
        self.state.try_get_mut(REGISTERS_STATE_KEY).unwrap().entries = entries;
        self.history.mark_saved();
    }

    pub(crate) fn register_changes(
        &self,
        named: &NamedRegisters,
        ring: &ClipboardRing,
    ) -> Result<Vec<ListedRegister>, String> {
        let state = self.state.try_get(REGISTERS_STATE_KEY).unwrap();
        let mut changes = Vec::new();
        let mut next = None;
        for (id, entry) in state.entries.iter().rev() {
            let Some(Anchor::Point(marker)) = self.annotations.get(*id).map(|a| a.anchor) else {
                return Err("Missing register label; undo the edit or reload with :e!".into());
            };
            let start = self.buffer.byte_to_char(marker.offset);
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
                let name = entry.register.name();
                let current = match entry.register {
                    Register::Named(slot) => named.get(slot),
                    Register::Numbered(index) => ring.get(usize::from(index)),
                    _ => return Err(format!("Register {name} is read-only")),
                };
                if current != entry.clip.as_ref() {
                    return Err(format!(
                        "Register {name} changed since opening :reg; reload with :e!"
                    ));
                }
                let clip = (start != end).then(|| {
                    let mut text: Vec<_> = self.buffer.chars(start..end).collect();
                    if entry.kind() == RangeKind::Linewise {
                        text.push(Character::Newline);
                    }
                    Clip::new(text, entry.kind())
                });
                changes.push(ListedRegister {
                    register: entry.register,
                    clip,
                });
            }
        }
        if next.unwrap_or(self.buffer.len()) != 0 {
            return Err("No register selected; use :reg followed by a register name".into());
        }
        Ok(changes)
    }

    pub(crate) fn register_edit_saved(&mut self, change: ListedRegister) {
        let state = self.state.try_get_mut(REGISTERS_STATE_KEY).unwrap();
        let (_, entry) = state
            .entries
            .iter_mut()
            .find(|(_, e)| e.register == change.register)
            .unwrap();
        *entry = change;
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
