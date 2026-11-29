//! A memory's `applies_to` (#326) as the tools, the command line, the store
//! and exports carry it: a list of targets, each exactly one of `command`
//! or `path`. [`super::target`] reads each one; this module checks the
//! shape, keeps the stored form and gives `record` the reading to echo.

use super::target::{self, Target, TargetRead};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// One step a memory is needed at: exactly one of its fields.
// A tagged object rather than a string, so a later kind is a new field
// beside these and never a new reading of an old one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AppliesTo {
    /// A command as typed, such as `git push` or `cargo test -p <crate>`: a program alone means every use of it, and a placeholder (`<name>` or `$VAR`) stands for one word, or one path component inside a path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// A file, or a folder ending in `/` for everything under it, relative to the repository root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// What a target given with neither or both fields is told.
const ONE_KIND: &str = "each applies_to entry takes exactly one of command or path";

impl AppliesTo {
    /// A command target.
    pub fn command(text: impl Into<String>) -> Self {
        Self {
            command: Some(text.into()),
            path: None,
        }
    }

    /// A path target.
    pub fn path(text: impl Into<String>) -> Self {
        Self {
            command: None,
            path: Some(text.into()),
        }
    }

    fn target(&self, index: usize) -> Result<Target, String> {
        match (&self.command, &self.path) {
            (Some(command), None) => Ok(Target::Command(command.clone())),
            (None, Some(path)) => Ok(Target::Path(path.clone())),
            _ => Err(format!("applies_to[{index}]: {ONE_KIND}")),
        }
    }

    fn of(target: &Target) -> Self {
        match target {
            Target::Command(text) => Self::command(text),
            Target::Path(text) => Self::path(text),
        }
    }
}

/// Reads `given`: each entry's shape, then every target as the parser
/// reads it, sorted and deduplicated. The refusal names the entry and
/// what to write instead.
pub(super) fn read(given: &[AppliesTo]) -> Result<Vec<TargetRead>, String> {
    let targets = given
        .iter()
        .enumerate()
        .map(|(index, entry)| entry.target(index))
        .collect::<Result<Vec<_>, _>>()?;
    target::read_all(&targets).map_err(|refusal| refusal.to_string())
}

/// The stored form of what [`read`] accepted, in its order.
pub(super) fn stored(read: &[TargetRead]) -> Vec<AppliesTo> {
    read.iter().map(|one| AppliesTo::of(&one.target)).collect()
}

/// `given` in its stored form: what [`read`] accepts, as it stores it.
pub(super) fn normalized(given: &[AppliesTo]) -> Result<Vec<AppliesTo>, String> {
    read(given).map(|read| stored(&read))
}

/// The column's text for `targets`, which are in their stored form.
pub(super) fn column(targets: &[AppliesTo]) -> String {
    serde_json::to_string(targets).expect("targets serialize as JSON")
}

/// The targets of `given` the parser reads, for the keyword index; an
/// entry of neither or both kinds, which no write stores, gives none.
pub(super) fn targets(given: &[AppliesTo]) -> Vec<Target> {
    given
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| entry.target(index).ok())
        .collect()
}

/// The targets a column's text holds.
pub(super) fn from_column(text: &str) -> serde_json::Result<Vec<AppliesTo>> {
    serde_json::from_str(text)
}

/// What `record` and `update` show of the targets they stored: each one
/// in its stored form, with how the parser read it.
pub(super) fn echo(read: &[TargetRead]) -> Value {
    Value::Array(
        read.iter()
            .map(|one| json!({one.target.kind(): one.target.text(), "read_as": one.read_as}))
            .collect(),
    )
}

/// Takes the command line's repeated `--applies-to-command` and
/// `--applies-to-path` into one list.
pub(super) fn from_flags(commands: Vec<String>, paths: Vec<String>) -> Vec<AppliesTo> {
    commands
        .into_iter()
        .map(AppliesTo::command)
        .chain(paths.into_iter().map(AppliesTo::path))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_takes_exactly_one_kind() {
        for entry in [
            AppliesTo::default(),
            AppliesTo {
                command: Some("git push".into()),
                path: Some("src/".into()),
            },
        ] {
            let Err(refused) = read(&[AppliesTo::command("cargo test"), entry]) else {
                panic!("an entry with neither or both kinds is refused");
            };
            assert_eq!(refused, format!("applies_to[1]: {ONE_KIND}"));
        }
    }

    #[test]
    fn the_column_round_trips_the_stored_form() {
        let given = [
            AppliesTo::path("src/render/"),
            AppliesTo::command("git push"),
            AppliesTo::command("git push"),
        ];
        let stored = normalized(&given).unwrap();
        assert_eq!(
            stored,
            [
                AppliesTo::command("git push"),
                AppliesTo::path("src/render/")
            ]
        );
        assert_eq!(
            column(&stored),
            r#"[{"command":"git push"},{"path":"src/render/"}]"#
        );
        assert_eq!(from_column(&column(&stored)).unwrap(), stored);
        assert_eq!(normalized(&stored).unwrap(), stored);
    }
}
