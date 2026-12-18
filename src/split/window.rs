use crate::document::DocumentId;
use crate::viewport::Viewport;
#[cfg(feature = "plugins")]
use crate::{
    command_line::settings::{
        descriptor::{SettingEffect, SettingValue},
        resolver::SettingsResolver,
    },
    error::{ErrorType, RiftError},
};
use crate::{document::definitions::DocumentOptions, state::UserSettings};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct WindowId(u64);

impl WindowId {
    #[must_use]
    pub(crate) const fn new(id: u64) -> Self {
        Self(id)
    }

    #[must_use]
    #[cfg(feature = "plugins")]
    pub(crate) const fn get(self) -> u64 {
        self.0
    }

    pub(crate) const fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

impl std::fmt::Display for WindowId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct WindowOptions {
    pub(crate) number: Option<bool>,
    pub(crate) wrap: Option<crate::document::definitions::WrapMode>,
    lsp_virtual_text: Option<bool>,
    diagnostic_tooltip: Option<bool>,
}

impl WindowOptions {
    pub(crate) fn shows_numbers(&self, doc: &DocumentOptions) -> bool {
        self.number.unwrap_or_else(|| doc.show_line_numbers())
    }

    pub(crate) fn lsp_virtual_text(&self, settings: &UserSettings) -> bool {
        self.lsp_virtual_text
            .unwrap_or_else(|| settings.lsp().virtual_text)
    }

    pub(crate) fn diagnostic_tooltip(&self, settings: &UserSettings) -> bool {
        self.diagnostic_tooltip
            .unwrap_or_else(|| settings.lsp().diagnostic_tooltip)
    }
}

#[cfg(feature = "plugins")]
#[derive(Clone, Copy)]
pub(crate) enum WindowOption {
    Number,
    Wrap,
    LspVirtualText,
    DiagnosticTooltip,
}

#[cfg(feature = "plugins")]
impl WindowOption {
    pub(crate) fn from_canonical(name: &str) -> Option<Self> {
        match name {
            "number" => Some(Self::Number),
            "wrap" => Some(Self::Wrap),
            "lsp.virtual_text" => Some(Self::LspVirtualText),
            "lsp.diagnostic_tooltip" => Some(Self::DiagnosticTooltip),
            _ => None,
        }
    }

    pub(crate) fn resolve(name: &str) -> Result<Self, RiftError> {
        let resolver = SettingsResolver::new(
            crate::document::definitions::create_document_settings_registry(),
            crate::state::definitions::create_settings_registry(),
        );
        resolver
            .canonical_name(name)
            .as_deref()
            .and_then(Self::from_canonical)
            .ok_or_else(|| {
                RiftError::new(
                    ErrorType::Settings,
                    "NOT_WINDOW_LOCAL",
                    format!("option \"{name}\" is not window-local"),
                )
            })
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Number => "number",
            Self::Wrap => "wrap",
            Self::LspVirtualText => "lsp.virtual_text",
            Self::DiagnosticTooltip => "lsp.diagnostic_tooltip",
        }
    }

    pub(crate) fn get(
        self,
        options: &WindowOptions,
        doc: &DocumentOptions,
        settings: &UserSettings,
    ) -> SettingValue {
        match self {
            Self::Number => SettingValue::Bool(options.shows_numbers(doc)),
            Self::Wrap => crate::document::definitions::WrapMode::setting_value(
                options.wrap.as_ref().or_else(|| doc.wrap()),
            ),
            Self::LspVirtualText => SettingValue::Bool(options.lsp_virtual_text(settings)),
            Self::DiagnosticTooltip => SettingValue::Bool(options.diagnostic_tooltip(settings)),
        }
    }

    pub(crate) fn set(
        self,
        options: &mut WindowOptions,
        value: Option<&str>,
    ) -> Result<SettingEffect, RiftError> {
        let name = self.name();
        match self {
            Self::Number | Self::Wrap => {
                let mut parsed = DocumentOptions::default();
                let effect = value
                    .map(|value| {
                        crate::document::definitions::create_document_settings_registry()
                            .set(name, Some(value), &mut parsed)
                            .map(|descriptor| descriptor.effect)
                    })
                    .transpose()?;
                match self {
                    Self::Number => options.number = effect.map(|_| parsed.show_line_numbers()),
                    _ => options.wrap = effect.and_then(|_| parsed.wrap().cloned()),
                }
                Ok(effect.unwrap_or(SettingEffect::Redraw))
            }
            Self::LspVirtualText | Self::DiagnosticTooltip => {
                let mut parsed = UserSettings::new();
                let effect = value
                    .map(|value| {
                        crate::state::definitions::create_settings_registry()
                            .set(name, Some(value), &mut parsed)
                            .map(|descriptor| descriptor.effect)
                    })
                    .transpose()?;
                match self {
                    Self::LspVirtualText => {
                        options.lsp_virtual_text = effect.map(|_| parsed.lsp().virtual_text);
                    }
                    _ => {
                        options.diagnostic_tooltip =
                            effect.map(|_| parsed.lsp().diagnostic_tooltip);
                    }
                }
                Ok(effect.unwrap_or(SettingEffect::Redraw))
            }
        }
    }
}

pub(crate) struct Window {
    pub(crate) document_id: DocumentId,
    pub(in crate::editor) previous_document_id: Option<DocumentId>,
    pub(crate) viewport: Viewport,
    pub(crate) options: WindowOptions,
    pub(super) saved_cursor: Option<usize>,
}

impl Window {
    #[must_use]
    pub(crate) fn new(document_id: DocumentId, rows: usize, cols: usize) -> Self {
        Self {
            document_id,
            previous_document_id: None,
            viewport: Viewport::new(rows, cols),
            options: WindowOptions::default(),
            saved_cursor: None,
        }
    }

    #[must_use]
    pub(crate) fn shows_numbers(&self, doc: &crate::document::Document) -> bool {
        self.options.shows_numbers(doc.options())
    }

    #[cfg(feature = "plugins")]
    pub(in crate::editor) const fn follows_buffer_cursor(&self) -> bool {
        self.saved_cursor.is_none()
    }

    pub(in crate::editor) fn view_cursor(&self, buffer: &crate::buffer::TextBuffer) -> usize {
        self.saved_cursor
            .map_or_else(|| buffer.cursor(), |position| position.min(buffer.len()))
    }
}
