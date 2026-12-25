//! `/settings` with words behind it: list the settings, explain one, or change it.

use super::{NoticeLevel, SlashCommandEffect, TuiAppState};
use crate::{
    overlay::PendingChanges,
    settings::{SettingKey, SettingRow},
};

/// The code of the notices.
const CODE: &str = "SETTINGS";

impl TuiAppState {
    /// Run `/settings <argument>`. Without an argument the panel opens.
    pub(super) fn settings_command(&mut self, argument: &str) -> SlashCommandEffect {
        let (name, value) = argument
            .split_once(char::is_whitespace)
            .unwrap_or((argument, ""));
        let value = value.trim();
        if name.is_empty() {
            self.open_settings();
            return SlashCommandEffect::Handled;
        }

        let rows = self.settings_rows();
        if value.is_empty()
            && ["list", "show"]
                .iter()
                .any(|word| name.eq_ignore_ascii_case(word))
        {
            let text = list(&rows, self.pending_settings());
            self.push_notice(NoticeLevel::Info, CODE, text);
            return SlashCommandEffect::Handled;
        }
        let command_rows = self.settings_command_rows();
        match find_change(&command_rows, name, value) {
            Ok(Request::Explain(row)) => {
                let text = explain(row, self.pending_settings());
                self.push_notice(NoticeLevel::Info, CODE, text);
                SlashCommandEffect::Handled
            }
            Ok(Request::Change { key, value }) => self.change_setting(key, value),
            Err(problem) => {
                self.push_notice(NoticeLevel::Warning, CODE, problem);
                SlashCommandEffect::Handled
            }
        }
    }

    fn change_setting(&mut self, key: SettingKey, value: String) -> SlashCommandEffect {
        if self.apply_own_setting(key, &value) {
            let text = format!("{} is now {value}.", key.label());
            self.push_notice(NoticeLevel::Success, CODE, text);
            if key == SettingKey::ExpandedOutput {
                return SlashCommandEffect::Handled;
            }
        } else if self.dock.active_turn_id.is_some() {
            let text = format!(
                "{} changes to {value} when the running turn is over.",
                key.label()
            );
            self.push_notice(NoticeLevel::Info, CODE, text);
        }
        SlashCommandEffect::SettingChanged { key, value }
    }
}

/// What the words behind `/settings` ask for.
enum Request<'row> {
    Explain(&'row SettingRow),
    Change { key: SettingKey, value: String },
}

fn find_change<'row>(
    rows: &'row [SettingRow],
    name: &str,
    value: &str,
) -> Result<Request<'row>, String> {
    let key = SettingKey::parse(name).ok_or_else(|| {
        format!(
            "There is no setting `{name}`. The settings are {}.",
            SettingKey::ALL.map(SettingKey::name).join(", ")
        )
    })?;
    let row = rows.iter().find(|row| row.key == key).ok_or_else(|| {
        format!(
            "`{}` needs a connected runtime. Nothing was changed.",
            key.name()
        )
    })?;
    if value.is_empty() {
        return Ok(Request::Explain(row));
    }
    if !row.is_editable() {
        return Err(format!(
            "`{}` cannot be changed here. {}.",
            key.name(),
            key.description()
        ));
    }
    let choice = row
        .choices
        .iter()
        .find(|choice| choice.eq_ignore_ascii_case(value));
    match choice {
        Some(choice) => Ok(Request::Change {
            key,
            value: (*choice).to_owned(),
        }),
        // It can also be a list of tools, which the host knows.
        None if key == SettingKey::ToolPack => Ok(Request::Change {
            key,
            value: value.to_owned(),
        }),
        None => Err(format!(
            "`{}` cannot be `{value}`. It takes {}.",
            key.name(),
            row.choices.join(", ")
        )),
    }
}

fn list(rows: &[SettingRow], pending: &PendingChanges) -> String {
    let width = widest(rows.iter().map(|row| row.key.name()));
    let mut lines = vec!["Change one with `/settings <name> <value>`.".to_owned()];
    let mut group = None;
    for row in rows {
        if group != Some(row.key.group()) {
            group = Some(row.key.group());
            lines.push(row.key.group().label().to_owned());
        }
        lines.push(format!(
            "  {:width$}  {}",
            row.key.name(),
            value_with_note(row, pending)
        ));
    }
    lines.join("\n")
}

fn explain(row: &SettingRow, pending: &PendingChanges) -> String {
    let width = widest(row.choices.iter().copied());
    let mut lines = vec![
        format!("{}: {}", row.key.label(), value_with_note(row, pending)),
        format!("{}.", row.key.description()),
    ];
    lines.extend(
        row.key
            .choices()
            .into_iter()
            .filter(|choice| row.choices.contains(&choice.value))
            .map(|choice| format!("  {:width$}  {}", choice.value, choice.description)),
    );
    lines.join("\n")
}

fn widest<'text>(texts: impl Iterator<Item = &'text str>) -> usize {
    texts.map(str::len).max().unwrap_or_default()
}

fn value_with_note(row: &SettingRow, pending: &PendingChanges) -> String {
    if let Some(value) = pending.value(row.key) {
        return format!("{value}  applying…  (now {})", row.value);
    }
    match &row.note {
        Some(note) => format!("{}  ({note})", row.value),
        None => row.value.clone(),
    }
}
