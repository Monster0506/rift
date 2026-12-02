use super::Editor;
use crate::command::Command;
use crate::error::RiftError;
use crate::floating_window::popup::PopupContent;
use crate::key::notation::format_key;
use crate::key::{Key, KeyCode, Mods};
use crate::mode::Mode;
use crate::plugin::ui::{select_messages, ConfirmChoice, PromptOutcome, PromptSpec};
use crate::plugin::{PluginGeneration, PluginMutation};
use crate::term::TerminalBackend;
use std::collections::VecDeque;

const VISIBLE_ITEMS: usize = 12;
const INPUT_HINT: &str = "Enter: accept  Esc: cancel";
const LIST_HINT: &str = "Enter: select  Esc: cancel";
const CONFIRM_HINT: &str = "Enter: choose  Esc: cancel";

#[derive(Default)]
pub(super) struct PluginUi {
    queue: VecDeque<Request>,
    active: Option<Active>,
    captures: VecDeque<Capture>,
}

struct Request {
    id: u64,
    origin: Option<PluginGeneration>,
    owner: Option<String>,
    spec: PromptSpec,
}

struct Capture {
    id: u64,
    origin: Option<PluginGeneration>,
    owner: Option<String>,
}

struct Active {
    id: u64,
    origin: Option<PluginGeneration>,
    owner: Option<String>,
    body: Body,
}

struct Completion {
    candidates: Vec<String>,
    selected: usize,
}

enum Body {
    Input {
        title: String,
        completion: Option<Completion>,
    },
    Select {
        title: String,
        items: Vec<String>,
        selected: usize,
    },
    Confirm {
        message: Vec<String>,
        choices: Vec<ConfirmChoice>,
        selected: usize,
    },
}

enum Step {
    Stay,
    Move(isize),
    Jump(usize),
    Finish(PromptOutcome),
}

fn single_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn ctrl(c: char) -> Key {
    Key::new(KeyCode::Char(c), Mods::CTRL)
}

fn is_cancel(key: Key) -> bool {
    key.is(Key::ESC) || key == ctrl('c')
}

fn digit(key: Key) -> Option<usize> {
    key.text()
        .and_then(|c| c.to_digit(10))
        .and_then(|d| usize::try_from(d).ok())
}

fn window(selected: usize, len: usize) -> std::ops::Range<usize> {
    let start = selected
        .saturating_sub(VISIBLE_ITEMS / 2)
        .min(len.saturating_sub(VISIBLE_ITEMS));
    start..(start + VISIBLE_ITEMS).min(len)
}

fn step_select(key: Key, selected: usize, len: usize) -> Step {
    if is_cancel(key) || key == Key::char('q') {
        return Step::Finish(PromptOutcome::Cancelled);
    }
    if key.is(Key::ENTER) {
        return Step::Finish(PromptOutcome::Choice(selected));
    }
    if len <= 9 {
        if let Some(index) = digit(key)
            .and_then(|d| d.checked_sub(1))
            .filter(|i| *i < len)
        {
            return Step::Finish(PromptOutcome::Choice(index));
        }
    }
    let page = isize::try_from(VISIBLE_ITEMS).unwrap_or(isize::MAX);
    if key == Key::SHIFT_TAB || key.is(Key::UP) || key == Key::char('k') || key == ctrl('p') {
        Step::Move(-1)
    } else if key.is(Key::TAB) || key.is(Key::DOWN) || key == Key::char('j') || key == ctrl('n') {
        Step::Move(1)
    } else if key.is(Key::PAGE_UP) {
        Step::Move(-page)
    } else if key.is(Key::PAGE_DOWN) {
        Step::Move(page)
    } else if key == Key::char('g') || key.code == KeyCode::Home {
        Step::Jump(0)
    } else if key == Key::char('G') || key.code == KeyCode::End {
        Step::Jump(len.saturating_sub(1))
    } else {
        Step::Stay
    }
}

fn step_confirm(key: Key, selected: usize, choices: &[ConfirmChoice]) -> Step {
    if is_cancel(key) {
        return Step::Finish(PromptOutcome::Cancelled);
    }
    if key.is(Key::ENTER) {
        return Step::Finish(PromptOutcome::Choice(selected));
    }
    if let Some(c) = key.text() {
        let lowered = c.to_lowercase().next();
        if let Some(index) = choices
            .iter()
            .position(|choice| choice.hotkey.is_some() && choice.hotkey == lowered)
        {
            return Step::Finish(PromptOutcome::Choice(index));
        }
    }
    if key == Key::SHIFT_TAB || key.code == KeyCode::Left || key == Key::char('h') {
        Step::Move(-1)
    } else if key.is(Key::TAB) || key.code == KeyCode::Right || key == Key::char('l') {
        Step::Move(1)
    } else {
        Step::Stay
    }
}

fn marked(items: &[String], selected: usize) -> Vec<String> {
    window(selected, items.len())
        .map(|index| {
            let marker = if index == selected { "> " } else { "  " };
            format!("{marker}{}", items[index])
        })
        .collect()
}

fn titled(title: &str, fallback: &str) -> String {
    if title.is_empty() {
        fallback.to_string()
    } else {
        title.to_string()
    }
}

fn content(body: &Body) -> PopupContent {
    match body {
        Body::Input { title, completion } => {
            let lines = match completion {
                Some(completion) => {
                    let mut lines = marked(&completion.candidates, completion.selected);
                    lines.push(format!(
                        "[{}/{}]",
                        completion.selected + 1,
                        completion.candidates.len()
                    ));
                    lines
                }
                None => vec![INPUT_HINT.to_string()],
            };
            PopupContent::new(titled(title, "Input"), lines)
        }
        Body::Select {
            title,
            items,
            selected,
        } => {
            let mut lines = marked(items, *selected);
            lines.push(format!("[{}/{}]  {LIST_HINT}", selected + 1, items.len()));
            PopupContent::new(titled(title, "Select"), lines)
        }
        Body::Confirm {
            message,
            choices,
            selected,
        } => {
            let mut lines = message.clone();
            lines.push(String::new());
            lines.push(
                choices
                    .iter()
                    .enumerate()
                    .map(|(index, choice)| {
                        if index == *selected {
                            format!("[{}]", choice.label)
                        } else {
                            format!(" {} ", choice.label)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("  "),
            );
            lines.push(CONFIRM_HINT.to_string());
            PopupContent::new("Confirm", lines)
        }
    }
}

impl<T: TerminalBackend> Editor<T> {
    pub(super) fn apply_plugin_ui_mutation(
        &mut self,
        mutation: PluginMutation,
        origin: Option<PluginGeneration>,
    ) {
        match mutation {
            PluginMutation::UiPrompt { id, owner, spec } => {
                self.plugin_ui.queue.push_back(Request {
                    id,
                    origin,
                    owner,
                    spec,
                });
                self.pump_plugin_prompts();
            }
            PluginMutation::UiCaptureKey { id, owner } => {
                self.plugin_ui
                    .captures
                    .push_back(Capture { id, origin, owner });
            }
            PluginMutation::UiMessages {
                callback,
                owner,
                query,
            } => {
                let entries = select_messages(self.state.notifications.message_log(), &query);
                self.call_plugins(|editor| {
                    editor
                        .plugin_host
                        .complete_ui_messages(&callback, owner.as_deref(), &entries);
                });
            }
            PluginMutation::UiStatusRefresh => self.request_frame(),
            _ => self.report_misrouted(),
        }
    }

    pub(super) fn refresh_plugin_ui(&mut self) {
        self.reconcile_input_prompt();
        self.pump_plugin_prompts();
        self.refresh_plugin_status();
    }

    fn refresh_plugin_status(&mut self) {
        if !self.plugin_host.status_wanted() {
            if !self.state.plugin_status.is_empty() {
                self.state.plugin_status.clear();
            }
            return;
        }
        if let Some(items) = self.call_plugins(|editor| editor.plugin_host.render_status()) {
            if self.state.plugin_status != items {
                self.state.plugin_status = items;
            }
        }
    }

    pub(super) fn plugin_ui_owns_popup(&self) -> bool {
        self.plugin_ui.active.is_some()
    }

    pub(super) fn plugin_ui_unload(&mut self, owner: &str) {
        self.plugin_ui
            .queue
            .retain(|request| request.owner.as_deref() != Some(owner));
        self.plugin_ui
            .captures
            .retain(|capture| capture.owner.as_deref() != Some(owner));
        if self
            .plugin_ui
            .active
            .as_ref()
            .is_some_and(|active| active.owner.as_deref() == Some(owner))
        {
            self.close_active_prompt();
            self.pump_plugin_prompts();
        }
        self.request_frame();
    }

    fn close_active_prompt(&mut self) -> Option<Active> {
        let active = self.plugin_ui.active.take()?;
        self.popup.close();
        if matches!(active.body, Body::Input { .. }) && self.current_mode == Mode::Rename {
            self.state.clear_command_line();
            self.set_mode(Mode::Normal);
        }
        self.request_frame();
        Some(active)
    }

    fn finish_active_prompt(&mut self, outcome: PromptOutcome) {
        let Some(active) = self.close_active_prompt() else {
            return;
        };
        self.call_plugins(|editor| {
            editor
                .plugin_host
                .deliver_ui_prompt(active.id, active.origin, outcome);
        });
        self.pump_plugin_prompts();
    }

    fn reconcile_input_prompt(&mut self) {
        let abandoned = matches!(
            self.plugin_ui.active,
            Some(Active {
                body: Body::Input { .. },
                ..
            })
        ) && self.current_mode != Mode::Rename;
        if abandoned {
            self.finish_active_prompt(PromptOutcome::Cancelled);
        }
    }

    fn pump_plugin_prompts(&mut self) {
        while self.plugin_ui.active.is_none() {
            if matches!(
                self.current_mode,
                Mode::Command | Mode::Search | Mode::Rename
            ) {
                return;
            }
            let Some(request) = self.plugin_ui.queue.pop_front() else {
                return;
            };
            if request
                .origin
                .is_some_and(|generation| !self.plugin_host.is_generation_active(generation))
            {
                continue;
            }
            self.open_prompt(request);
        }
    }

    fn open_prompt(&mut self, request: Request) {
        let Request {
            id,
            origin,
            owner,
            spec,
        } = request;
        let body = match spec {
            PromptSpec::Input { prompt, default } => {
                self.state.completion_session = None;
                self.state.clear_command_line();
                for c in default.chars().filter(|c| !c.is_control()) {
                    self.state.append_to_command_line(c);
                }
                self.set_mode(Mode::Rename);
                Body::Input {
                    title: single_line(&prompt),
                    completion: None,
                }
            }
            PromptSpec::Select { prompt, items } => Body::Select {
                title: single_line(&prompt),
                items: items.iter().map(|item| single_line(item)).collect(),
                selected: 0,
            },
            PromptSpec::Confirm { message, choices } => Body::Confirm {
                message: message.lines().map(single_line).collect(),
                choices,
                selected: 0,
            },
        };
        let empty = matches!(&body, Body::Select { items, .. } if items.is_empty());
        self.plugin_ui.active = Some(Active {
            id,
            origin,
            owner,
            body,
        });
        if empty {
            self.finish_active_prompt(PromptOutcome::Cancelled);
        } else {
            self.sync_prompt_popup();
            self.request_frame();
        }
    }

    fn sync_prompt_popup(&mut self) {
        if let Some(active) = &self.plugin_ui.active {
            self.popup.open(content(&active.body));
        }
    }

    pub(super) fn handle_plugin_ui_key(&mut self, key: Key) -> Result<bool, RiftError> {
        self.reconcile_input_prompt();
        if self.plugin_ui.active.is_some() {
            return self.handle_prompt_key(key);
        }
        while let Some(capture) = self.plugin_ui.captures.pop_front() {
            if capture
                .origin
                .is_some_and(|generation| !self.plugin_host.is_generation_active(generation))
            {
                continue;
            }
            let notation = format_key(key);
            self.call_plugins(|editor| {
                editor
                    .plugin_host
                    .deliver_ui_key(capture.id, capture.origin, &notation);
            });
            self.update_state_and_render(key, Command::Noop)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn handle_prompt_key(&mut self, key: Key) -> Result<bool, RiftError> {
        let step = match self
            .plugin_ui
            .active
            .as_mut()
            .map(|active| &mut active.body)
        {
            Some(Body::Input { completion, .. }) => {
                if is_cancel(key) {
                    Step::Finish(PromptOutcome::Cancelled)
                } else if key.is(Key::ENTER) {
                    Step::Finish(PromptOutcome::Text(self.state.command_line.clone()))
                } else if key.is(Key::TAB) {
                    self.cycle_input_completion(key == Key::SHIFT_TAB);
                    self.update_state_and_render(key, Command::Noop)?;
                    return Ok(true);
                } else {
                    if completion.take().is_some() {
                        self.sync_prompt_popup();
                    }
                    return Ok(false);
                }
            }
            Some(Body::Select {
                items, selected, ..
            }) => step_select(key, *selected, items.len()),
            Some(Body::Confirm {
                choices, selected, ..
            }) => step_confirm(key, *selected, choices),
            None => return Ok(false),
        };
        match step {
            Step::Finish(outcome) => self.finish_active_prompt(outcome),
            Step::Move(delta) => self.move_prompt_selection(delta),
            Step::Jump(index) => self.jump_prompt_selection(index),
            Step::Stay => {}
        }
        self.update_state_and_render(key, Command::Noop)?;
        Ok(true)
    }

    fn move_prompt_selection(&mut self, delta: isize) {
        let Some(active) = &mut self.plugin_ui.active else {
            return;
        };
        let (selected, len) = match &mut active.body {
            Body::Select {
                items, selected, ..
            } => (selected, items.len()),
            Body::Confirm {
                choices, selected, ..
            } => (selected, choices.len()),
            Body::Input { .. } => return,
        };
        let len = isize::try_from(len).unwrap_or(isize::MAX);
        let current = isize::try_from(*selected).unwrap_or(0);
        let next = if delta.abs() == 1 {
            (current + delta).rem_euclid(len)
        } else {
            (current + delta).clamp(0, len - 1)
        };
        *selected = usize::try_from(next).unwrap_or(0);
        self.sync_prompt_popup();
    }

    fn jump_prompt_selection(&mut self, index: usize) {
        if let Some(Active {
            body: Body::Select { selected, .. },
            ..
        }) = &mut self.plugin_ui.active
        {
            *selected = index;
            self.sync_prompt_popup();
        }
    }

    fn cycle_input_completion(&mut self, backwards: bool) {
        let Some(Active {
            id,
            origin,
            body: Body::Input { completion, .. },
            ..
        }) = &mut self.plugin_ui.active
        else {
            return;
        };
        let (id, origin) = (*id, *origin);
        let chosen = if let Some(completion) = completion {
            let len = completion.candidates.len();
            completion.selected = if backwards {
                (completion.selected + len - 1) % len
            } else {
                (completion.selected + 1) % len
            };
            completion.candidates[completion.selected].clone()
        } else {
            let text = self.state.command_line.clone();
            let candidates =
                self.call_plugins(|editor| editor.plugin_host.complete_ui_input(id, origin, &text));
            let Some(Active {
                body: Body::Input { completion, .. },
                ..
            }) = &mut self.plugin_ui.active
            else {
                return;
            };
            if candidates.is_empty() {
                return;
            }
            let selected = if backwards { candidates.len() - 1 } else { 0 };
            let chosen = candidates[selected].clone();
            *completion = Some(Completion {
                candidates,
                selected,
            });
            chosen
        };
        self.state.clear_command_line();
        for c in chosen.chars().filter(|c| !c.is_control()) {
            self.state.append_to_command_line(c);
        }
        self.sync_prompt_popup();
    }
}
