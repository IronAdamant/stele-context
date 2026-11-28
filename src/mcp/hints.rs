//! Hints that fit the session (2.6, the suite's contract C3).
//!
//! Every hint, piece of advice, error or ready-made next call that names a
//! Stele tool goes through `Hints`:
//!
//! - `name(tool)` is the tool as the agent sees it. Behind Mem-Harness the
//!   harness sets `MEM_HARNESS_TOOL_PREFIX` (for example `stele_`) and the
//!   agent calls `stele_index`; unset, the name is Stele's own.
//! - `offers(tool)` is false for a tool this session does not have: not in
//!   the `STELE_MCP_MODE` catalogue, or switched off by `STELE_TOOLS`,
//!   `STELE_DISABLE` or the AGENTS.md `agent-tools` block. A hint never
//!   names such a tool.
//! - `harnessed()` is true under `MEM_HARNESS=1`: advice that only fits a
//!   standalone setup (an `mcp_config` block to paste) is left out.

use super::groups::Selection;

#[derive(Clone, Debug)]
pub(crate) struct Hints {
    prefix: Option<String>,
    harness: bool,
    selection: Selection,
    catalogue: Vec<&'static str>,
}

impl Hints {
    /// This process's session: the environment, plus the server's live
    /// tool groups (or, outside the server, the env lists and AGENTS.md of
    /// `project`).
    pub(crate) fn current(project: &std::path::Path) -> Hints {
        #[cfg(test)]
        if let Some(hints) = overridden() {
            return hints;
        }
        let harness = std::env::var("MEM_HARNESS")
            .map(|value| !value.trim().is_empty() && value.trim() != "0")
            .unwrap_or(false);
        Hints {
            prefix: std::env::var("MEM_HARNESS_TOOL_PREFIX").ok(),
            harness,
            selection: super::groups::session_selection(project),
            catalogue: super::mode_tool_names(),
        }
    }

    /// The session of the project this process runs in.
    pub(crate) fn here() -> Hints {
        let cwd = std::env::current_dir().unwrap_or_default();
        let project = crate::root::detect_project_root(&cwd).unwrap_or(cwd);
        Hints::current(&project)
    }

    /// A session with these settings, for tests.
    #[cfg(test)]
    pub(crate) fn with(
        prefix: Option<&str>,
        harness: bool,
        selection: Selection,
        mode: &str,
    ) -> Hints {
        Hints {
            prefix: prefix.map(str::to_string),
            harness,
            selection,
            catalogue: super::mode_names(mode),
        }
    }

    pub(crate) fn name(&self, tool: &str) -> String {
        match &self.prefix {
            Some(prefix) => format!("{prefix}{tool}"),
            None => tool.to_string(),
        }
    }

    pub(crate) fn offers(&self, tool: &str) -> bool {
        (self.catalogue.contains(&tool) || tool == "job_status")
            && self.selection.hidden(tool).is_none()
    }

    pub(crate) fn harnessed(&self) -> bool {
        self.harness
    }

    /// The call that builds the index for `paths`, as this agent makes it:
    /// the MCP tool when the session has it (or the harness fronts Stele),
    /// else the CLI command.
    pub(crate) fn index_call(&self, paths: &[String]) -> String {
        let quoted: Vec<String> = paths.iter().map(|path| format!("\"{path}\"")).collect();
        if self.offers("index") {
            format!("{} paths=[{}]", self.name("index"), quoted.join(","))
        } else {
            format!("stele-context index {}", paths.join(" "))
        }
    }

    /// Every tool name of the full catalogue this session does not offer.
    #[cfg(test)]
    pub(crate) fn withheld(&self) -> Vec<&'static str> {
        super::mode_names("full")
            .into_iter()
            .filter(|tool| !self.offers(tool))
            .collect()
    }
}

#[cfg(test)]
static OVERRIDE: std::sync::Mutex<Vec<(std::thread::ThreadId, Hints)>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(test)]
fn overridden() -> Option<Hints> {
    let me = std::thread::current().id();
    let slots = OVERRIDE.lock().ok()?;
    slots
        .iter()
        .find(|(id, _)| *id == me)
        .map(|(_, hints)| hints.clone())
}

/// Test helper: run `body` as if this thread's session were `hints`.
#[cfg(test)]
pub(crate) fn as_session<T>(hints: Hints, body: impl FnOnce() -> T) -> T {
    let me = std::thread::current().id();
    if let Ok(mut slots) = OVERRIDE.lock() {
        slots.retain(|(id, _)| *id != me);
        slots.push((me, hints));
    }
    let out = body();
    if let Ok(mut slots) = OVERRIDE.lock() {
        slots.retain(|(id, _)| *id != me);
    }
    out
}

/// Test helper: every string inside a JSON value.
#[cfg(test)]
pub(crate) fn strings_of(value: &crate::json::Value, out: &mut Vec<String>) {
    use crate::json::Value;
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| strings_of(item, out)),
        Value::Object(pairs) => pairs.iter().for_each(|(_, item)| strings_of(item, out)),
        _ => {}
    }
}

/// Test helper: the withheld tools a text names. A name with an underscore
/// counts as a whole word; a plain word (`index`, `search`, `query`) counts
/// only where it reads as a call: in backticks, or followed by `(` or ` paths=`.
#[cfg(test)]
pub(crate) fn names_withheld(text: &str, withheld: &[&str]) -> Vec<String> {
    let mut found = Vec::new();
    for tool in withheld {
        let hit = if tool.contains('_') {
            text.match_indices(tool).any(|(at, _)| {
                let before = text[..at].chars().next_back();
                let after = text[at + tool.len()..].chars().next();
                let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
                !word(before) && !word(after)
            })
        } else {
            [
                format!("`{tool}`"),
                format!("{tool}("),
                format!("{tool} paths="),
                format!("{tool} symbol="),
            ]
            .iter()
            .any(|form| text.contains(form.as_str()))
        };
        if hit {
            found.push(format!("{tool} in: {text}"));
        }
    }
    found
}
