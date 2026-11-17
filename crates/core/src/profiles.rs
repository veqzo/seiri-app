//! In-memory profile validation and editing. No filesystem or agent access.

use std::collections::BTreeSet;
use toml_edit::{DocumentMut, Item, Value};

pub const MAX_PROFILE_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scope {
    Global,
    Project,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Project => "project",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum AgentId {
    Claude,
    Codex,
    Antigravity,
}

impl AgentId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "antigravity" => Some(Self::Antigravity),
            _ => None,
        }
    }
}

/// Validated references, not proof that library items or adapters exist.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProfileSummary {
    pub name: String,
    pub scope: Scope,
    pub targets: Vec<AgentId>,
    pub skills: Vec<String>,
    pub agents: Vec<String>,
    pub commands: Vec<String>,
    pub mcp: Vec<String>,
    pub instructions: Option<String>,
}

/// Editable library references only; settings and targets stay in the document.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProfileReferences {
    pub mcp: Vec<String>,
    pub skills: Vec<String>,
    pub agents: Vec<String>,
    pub commands: Vec<String>,
    pub instructions: Option<String>,
}

impl ProfileSummary {
    pub fn references(&self) -> ProfileReferences {
        ProfileReferences {
            mcp: self.mcp.clone(),
            skills: self.skills.clone(),
            agents: self.agents.clone(),
            commands: self.commands.clone(),
            instructions: self.instructions.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileField {
    Name,
    Scope,
    Targets,
    Skills,
    Agents,
    Commands,
    Mcp,
    Instructions,
    Settings,
    McpTools,
}

/// Errors contain no caller-supplied keys, values or parser source snippets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileError {
    TooLarge,
    Syntax,
    UnknownField,
    InvalidField(ProfileField),
}

impl std::fmt::Display for ProfileError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge => formatter.write_str("Profile exceeds the input size limit"),
            Self::Syntax => formatter.write_str("Invalid profile TOML syntax"),
            Self::UnknownField => formatter.write_str("Unknown profile field"),
            Self::InvalidField(field) => write!(formatter, "Invalid profile field: {field:?}"),
        }
    }
}

impl std::error::Error for ProfileError {}

/// Keeps source bytes for exact unchanged output and a format-preserving edit
/// document. Intentionally no Debug: settings may contain sensitive values.
#[derive(Clone)]
pub struct ProfileDocument {
    source: String,
    document: DocumentMut,
    summary: ProfileSummary,
}

impl ProfileDocument {
    /// Update targets without changing other profile fields.
    pub fn set_targets(&mut self, targets: &[AgentId]) -> Result<(), ProfileError> {
        if self.summary.targets == targets {
            return Ok(());
        }
        if !bounded_targets(targets) {
            return Err(ProfileError::InvalidField(ProfileField::Targets));
        }
        let mut document = self.document.clone();
        let mut array = document["targets"].as_array().cloned().unwrap_or_default();
        let old = array.clone();
        array.clear();
        for target in targets {
            if let Some(value) = old
                .iter()
                .find(|value| value.as_str() == Some(target.as_str()))
            {
                array.push_formatted(value.clone());
            } else {
                array.push(target.as_str());
            }
        }
        let mut value = Value::Array(array);
        if let Some(old) = document.get("targets").and_then(Item::as_value) {
            *value.decor_mut() = old.decor().clone();
        }
        document["targets"] = Item::Value(value);
        let updated = Self::parse(&document.to_string())?;
        *self = updated;
        Ok(())
    }

    pub fn create(name: &str, scope: Scope, targets: &[AgentId]) -> Result<Self, ProfileError> {
        // Bound caller data before allocating TOML values. At most three unique
        // agent IDs exist; parse() applies the remaining contract validation.
        if !valid_item_name(name) {
            return Err(ProfileError::InvalidField(ProfileField::Name));
        }
        if !bounded_targets(targets) {
            return Err(ProfileError::InvalidField(ProfileField::Targets));
        }
        let mut document = DocumentMut::new();
        document["name"] = toml_edit::value(name);
        document["scope"] = toml_edit::value(scope.as_str());
        document["targets"] = Item::Value(Value::Array(
            targets.iter().map(|target| target.as_str()).collect(),
        ));
        Self::parse(&document.to_string())
    }

    pub fn parse(source: &str) -> Result<Self, ProfileError> {
        if source.len() > MAX_PROFILE_BYTES {
            return Err(ProfileError::TooLarge);
        }
        let document = source
            .parse::<DocumentMut>()
            .map_err(|_| ProfileError::Syntax)?;
        let summary = validate(&document)?;
        Ok(Self {
            source: source.to_owned(),
            document,
            summary,
        })
    }

    pub fn summary(&self) -> &ProfileSummary {
        &self.summary
    }

    /// Presence only: preview must not expose tool rule values.
    pub fn has_tool_rules(&self) -> bool {
        self.document
            .get("mcp_tools")
            .and_then(Item::as_table_like)
            .is_some_and(|table| !table.is_empty())
    }

    /// The raw `[settings]` table; `settings_overlay::desired` validates it.
    pub(crate) fn settings_table(&self) -> Option<&dyn toml_edit::TableLike> {
        self.document.get("settings").and_then(Item::as_table_like)
    }

    /// Validation failures leave both the document and summary unchanged.
    pub fn rename(&mut self, name: &str) -> Result<(), ProfileError> {
        if !valid_item_name(name) {
            return Err(ProfileError::InvalidField(ProfileField::Name));
        }
        if name == self.summary.name {
            return Ok(());
        }
        let mut document = self.document.clone();
        let value = document["name"]
            .as_value_mut()
            .expect("validated string name");
        let decor = value.decor().clone();
        *value = Value::from(name);
        *value.decor_mut() = decor;
        let source = document.to_string();
        if source.len() > MAX_PROFILE_BYTES {
            return Err(ProfileError::TooLarge);
        }
        self.document = document;
        self.source = source;
        self.summary.name = name.to_owned();
        Ok(())
    }

    /// Produce an independent copy. Name availability is a persistence concern.
    pub fn duplicate(&self, name: &str) -> Result<Self, ProfileError> {
        let mut duplicate = self.clone();
        duplicate.rename(name)?;
        Ok(duplicate)
    }

    pub fn to_toml(&self) -> String {
        self.source.clone()
    }

    /// Failed validation leaves the original source and summary unchanged.
    pub fn set_references(&mut self, references: &ProfileReferences) -> Result<(), ProfileError> {
        if &self.summary.references() == references {
            return Ok(());
        }
        let input_bytes = references
            .skills
            .iter()
            .chain(&references.mcp)
            .chain(&references.agents)
            .chain(&references.commands)
            .chain(references.instructions.iter())
            .try_fold(0usize, |total, value| total.checked_add(value.len() + 4));
        if input_bytes.is_none_or(|bytes| bytes > MAX_PROFILE_BYTES) {
            return Err(ProfileError::TooLarge);
        }
        let mut document = self.document.clone();
        for (field, values, previous) in [
            ("mcp", &references.mcp, &self.summary.mcp),
            ("skills", &references.skills, &self.summary.skills),
            ("agents", &references.agents, &self.summary.agents),
            ("commands", &references.commands, &self.summary.commands),
        ] {
            if values == previous {
                continue;
            }
            let old_array = document
                .get(field)
                .and_then(Item::as_array)
                .cloned()
                .unwrap_or_default();
            let mut array = old_array.clone();
            array.clear();
            for name in values {
                if let Some(old_value) = old_array
                    .iter()
                    .find(|value| value.as_str() == Some(name.as_str()))
                {
                    array.push_formatted(old_value.clone());
                } else {
                    array.push(name.as_str());
                }
            }
            let mut value = Value::Array(array);
            if let Some(old) = document.get(field).and_then(Item::as_value) {
                *value.decor_mut() = old.decor().clone();
            }
            document[field] = Item::Value(value);
        }
        if references.instructions != self.summary.instructions {
            if let Some(name) = &references.instructions {
                let mut value = Value::from(name.as_str());
                if let Some(old) = document.get("instructions").and_then(Item::as_value) {
                    *value.decor_mut() = old.decor().clone();
                }
                document["instructions"] = Item::Value(value);
            } else {
                document.remove("instructions");
            }
        }
        *self = Self::parse(&document.to_string())?;
        Ok(())
    }
}

/// At most one entry per agent, so three at most.
fn bounded_targets(targets: &[AgentId]) -> bool {
    targets.len() <= 3 && targets.iter().collect::<BTreeSet<_>>().len() == targets.len()
}

fn valid_item_name(name: &str) -> bool {
    let valid_first = name
        .bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
    valid_first
        && name.len() <= 64
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._-".contains(&byte)
        })
}

fn strings(
    item: Option<&Item>,
    field: ProfileField,
    names: bool,
) -> Result<Vec<String>, ProfileError> {
    let Some(item) = item else {
        return Ok(Vec::new());
    };
    let invalid = ProfileError::InvalidField(field);
    let array = item.as_array().ok_or(invalid)?;
    let mut seen = BTreeSet::new();
    let mut values = Vec::new();
    for value in array {
        let text = value.as_str().ok_or(invalid)?;
        if (names && !valid_item_name(text)) || (!names && text.is_empty()) || !seen.insert(text) {
            return Err(invalid);
        }
        values.push(text.to_owned());
    }
    Ok(values)
}

fn validate(document: &DocumentMut) -> Result<ProfileSummary, ProfileError> {
    const FIELDS: &[&str] = &[
        "name",
        "scope",
        "targets",
        "skills",
        "agents",
        "commands",
        "mcp",
        "instructions",
        "settings",
        "mcp_tools",
    ];
    if document.iter().any(|(key, _)| !FIELDS.contains(&key)) {
        return Err(ProfileError::UnknownField);
    }
    let name = document
        .get("name")
        .and_then(Item::as_str)
        .filter(|name| valid_item_name(name))
        .ok_or(ProfileError::InvalidField(ProfileField::Name))?
        .to_owned();
    let scope = match document.get("scope").and_then(Item::as_str) {
        Some("global") => Scope::Global,
        Some("project") => Scope::Project,
        _ => return Err(ProfileError::InvalidField(ProfileField::Scope)),
    };
    let targets = strings(document.get("targets"), ProfileField::Targets, false)?;
    if targets.is_empty() {
        return Err(ProfileError::InvalidField(ProfileField::Targets));
    }
    let targets = targets
        .iter()
        .map(|target| {
            AgentId::parse(target).ok_or(ProfileError::InvalidField(ProfileField::Targets))
        })
        .collect::<Result<_, _>>()?;
    let instructions = match document.get("instructions") {
        None => None,
        Some(item) => Some(
            item.as_str()
                .filter(|name| valid_item_name(name))
                .ok_or(ProfileError::InvalidField(ProfileField::Instructions))?
                .to_owned(),
        ),
    };
    if let Some(settings) = document.get("settings") {
        let invalid = ProfileError::InvalidField(ProfileField::Settings);
        let settings = settings.as_table_like().ok_or(invalid)?;
        for (agent, item) in settings.iter() {
            if AgentId::parse(agent).is_none() || item.as_table_like().is_none() {
                return Err(invalid);
            }
        }
    }
    if let Some(tools) = document.get("mcp_tools") {
        let invalid = ProfileError::InvalidField(ProfileField::McpTools);
        for (name, item) in tools.as_table_like().ok_or(invalid)?.iter() {
            if !valid_item_name(name) {
                return Err(invalid);
            }
            strings(Some(item), ProfileField::McpTools, false)?;
        }
    }
    Ok(ProfileSummary {
        name,
        scope,
        targets,
        skills: strings(document.get("skills"), ProfileField::Skills, true)?,
        agents: strings(document.get("agents"), ProfileField::Agents, true)?,
        commands: strings(document.get("commands"), ProfileField::Commands, true)?,
        mcp: strings(document.get("mcp"), ProfileField::Mcp, true)?,
        instructions,
    })
}
