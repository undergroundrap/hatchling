//! The `Tool` trait and the fixed `ToolRegistry`.
//!
//! The model never defines tools. The host constructs the registry;
//! the model only names tools and supplies arguments. Arguments are
//! validated against the tool's JSON Schema before `execute` runs,
//! so tools can assume well-typed input.

use serde_json::Value;
use std::collections::HashMap;

use crate::Error;

/// A single tool call requested by the model.
#[derive(Debug, Clone)]
pub struct ToolCall {
    /// The tool's registry name.
    pub name: String,
    /// The arguments, validated against the tool's schema before
    /// execution. A string when the model's weren't JSON, which no schema
    /// takes (#1062).
    pub arguments: Value,
}

/// The result of executing a tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolOutput {
    /// Execution succeeded; the value goes back to the model.
    Ok(Value),
    /// Execution failed; the reason goes back to the model as
    /// information, not as a loop-stopping error.
    Err(String),
}

/// A tool the loop can execute.
///
/// Implementations must be deterministic in their schema: the same
/// tool always reports the same `parameters_schema`.
pub trait Tool: Send + Sync {
    /// The registry name the model uses to call this tool.
    fn name(&self) -> &'static str;

    /// A human-readable description, shown to the model.
    fn description(&self) -> &'static str;

    /// The JSON Schema the model's arguments must satisfy. Validated
    /// before `execute` runs.
    fn parameters_schema(&self) -> Value;

    /// The arguments a model meant by `arguments`, which don't fit the
    /// schema, when they can mean only one thing (#1073). `None`, as a
    /// tool says unless it's made to, refuses them.
    ///
    /// What's returned is checked against the schema as any arguments
    /// are. Never guess what a call may reach: a path, a site, a
    /// recipient, a grant.
    fn meant(&self, _arguments: &Value) -> Option<Value> {
        None
    }

    /// Execute the tool. `arguments` have already passed schema
    /// validation; implementations still handle semantic errors
    /// (unknown names, denied grants) by returning
    /// `ToolOutput::Err`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ToolFailed`] when execution itself fails
    /// outside the feedback path. Semantic failures (denied grants,
    /// missing secrets) are `ToolOutput::Err`, not `Error`.
    fn execute(&self, arguments: Value) -> Result<ToolOutput, Error>;
}

/// The fixed set of tools the loop may call.
///
/// Constructed by the host. The model cannot add, remove, or
/// redefine entries.
#[derive(Default)]
pub struct ToolRegistry<'a> {
    tools: HashMap<String, Box<dyn Tool + 'a>>,
}

impl<'a> ToolRegistry<'a> {
    /// An empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a tool. A later registration under the same name
    /// replaces the earlier one; the host controls the final set.
    pub fn register(&mut self, tool: Box<dyn Tool + 'a>) {
        self.tools.insert(tool.name().to_owned(), tool);
    }

    /// Look up a tool by the name the model supplied.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&(dyn Tool + 'a)> {
        self.tools.get(name).map(AsRef::as_ref)
    }

    /// The tool descriptions shown to the model, in name order (#883).
    ///
    /// The same tools are listed the same way in every run. Tool
    /// definitions sit near the top of a request, before the conversation,
    /// so a model server that reuses a cached prompt prefix (Ollama's KV
    /// cache, a hosted provider's prompt cache) can reuse it from one run
    /// to the next. Listed in the map's own order, which changes with each
    /// process, it never could: on gemma4:12b, an 8,400-token prompt took
    /// about 4.4 s each time instead of 0.5 s.
    #[must_use]
    pub fn descriptions(&self) -> Vec<ToolDescription> {
        let mut descriptions: Vec<ToolDescription> = self
            .tools
            .values()
            .map(|t| ToolDescription {
                name: t.name().to_owned(),
                description: t.description().to_owned(),
                parameters_schema: t.parameters_schema(),
            })
            .collect();
        descriptions.sort_by(|a, b| a.name.cmp(&b.name));
        descriptions
    }

    /// Checks a call without running it: its tool is registered, and its
    /// arguments fit the tool's schema.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnknownTool`] when the name is not registered,
    /// [`Error::InvalidArguments`] when validation fails.
    pub fn check(&self, call: &ToolCall) -> Result<(), Error> {
        self.fitted(call).map(|_| ())
    }

    /// The tool `call` names, and its arguments as they fit the tool's
    /// schema: as the model gave them, or as the tool says it
    /// [meant](Tool::meant).
    fn fitted(&self, call: &ToolCall) -> Result<(&(dyn Tool + 'a), Value), Error> {
        let tool = self
            .get(&call.name)
            .ok_or_else(|| Error::UnknownTool(call.name.clone()))?;
        let Err(misfit) = validate_arguments(tool, &call.arguments) else {
            return Ok((tool, call.arguments.clone()));
        };
        tool.meant(&call.arguments)
            .filter(|meant| validate_arguments(tool, meant).is_ok())
            .map(|meant| (tool, meant))
            .ok_or(misfit)
    }

    /// Validate a call's arguments against the named tool's schema,
    /// then execute it. Unknown names and schema violations stop
    /// before execution.
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnknownTool`] when the name is not
    /// registered, [`Error::InvalidArguments`] when validation
    /// fails.
    pub fn call(&self, call: &ToolCall) -> Result<ToolOutput, Error> {
        let (tool, arguments) = self.fitted(call)?;
        tool.execute(arguments)
    }
}

/// The subset of a tool's definition shown to the model.
#[derive(Debug, Clone)]
pub struct ToolDescription {
    /// Registry name.
    pub name: String,
    /// Human-readable description.
    pub description: String,
    /// JSON Schema for arguments.
    pub parameters_schema: Value,
}

/// Validate arguments against the tool's JSON Schema.
///
/// This is a minimal hand-rolled validator for the subset of JSON
/// Schema that tools actually use: `type: "object"`, `properties`
/// with scalar types, `required` fields, and `additionalProperties`.
/// The full `jsonschema` crate was rejected because its transitive
/// tree (reqwest, hyper, …) violates the workspace's cargo-deny bans.
///
/// # Errors
///
/// Returns [`Error::InvalidArguments`] when the schema itself is
/// malformed or the arguments violate it.
fn validate_arguments(tool: &dyn Tool, arguments: &Value) -> Result<(), Error> {
    let schema = tool.parameters_schema();
    validate_against_schema(tool.name(), &schema, arguments)
}

/// The subset of JSON Schema we support. Schemas outside this subset
/// are rejected at validation time — tools must stay within it.
fn validate_against_schema(tool: &str, schema: &Value, value: &Value) -> Result<(), Error> {
    let invalid = |reason: String| Error::InvalidArguments {
        tool: tool.to_owned(),
        reason,
    };

    // Only object schemas are supported at the top level.
    let schema_type = schema.get("type").and_then(Value::as_str);
    if schema_type != Some("object") {
        return Err(invalid(format!(
            "unsupported schema type: {schema_type:?} (only 'object' is supported)"
        )));
    }
    let obj = value.as_object().ok_or_else(|| {
        invalid(String::from(if value.is_string() {
            "arguments must be a JSON object, and these are text, or not valid JSON"
        } else {
            "arguments must be a JSON object"
        }))
    })?;

    // Check required fields. A `required` entry that is not an
    // array of strings is outside the supported subset: reject
    // fail-closed rather than silently skipping the constraint.
    if let Some(required) = schema.get("required") {
        let required = required.as_array().ok_or_else(|| {
            invalid(String::from(
                "schema 'required' must be an array of strings",
            ))
        })?;
        for req in required {
            let name = req.as_str().ok_or_else(|| {
                invalid(String::from(
                    "schema 'required' must be an array of strings",
                ))
            })?;
            if !obj.contains_key(name) {
                return Err(invalid(format!("missing required field: '{name}'")));
            }
        }
    }

    // Check properties. A `properties` entry that is not an object is
    // outside the supported subset: reject fail-closed rather than
    // silently skipping validation.
    let properties = if let Some(props) = schema.get("properties") {
        Some(
            props
                .as_object()
                .ok_or_else(|| invalid(String::from("schema 'properties' must be an object")))?,
        )
    } else {
        None
    };
    let additional = schema.get("additionalProperties");

    for (key, val) in obj {
        if let Some(props) = properties {
            if let Some(prop_schema) = props.get(key) {
                validate_value_type(tool, key, prop_schema, val)?;
                continue;
            }
        }
        // Field not in properties: check additionalProperties.
        match additional {
            // Absent or explicitly true: extra fields are allowed.
            None | Some(Value::Bool(true)) => {}
            Some(Value::Bool(false)) => {
                return Err(invalid(format!("unexpected field: '{key}'")));
            }
            Some(schema) => {
                // A non-object additionalProperties is outside the
                // supported subset: reject fail-closed rather than
                // silently allowing the extra field.
                if !schema.is_object() {
                    return Err(invalid(format!(
                        "unsupported additionalProperties schema: {schema}"
                    )));
                }
                validate_value_type(tool, key, schema, val)?;
            }
        }
    }

    Ok(())
}

/// Validate a single value against its property schema.
fn validate_value_type(
    tool: &str,
    field: &str,
    schema: &Value,
    value: &Value,
) -> Result<(), Error> {
    let invalid = |reason: String| Error::InvalidArguments {
        tool: tool.to_owned(),
        reason,
    };

    let expected = schema.get("type").and_then(Value::as_str);
    let ok = match expected {
        Some("string") => value.is_string(),
        Some("number") => value.is_number(),
        Some("integer") => value.is_i64() || value.is_u64(),
        Some("boolean") => value.is_boolean(),
        Some("object") => value.is_object(),
        Some("array") => value.is_array(),
        Some("null") => value.is_null(),
        // No type constraint: allow anything.
        None => true,
        Some(other) => {
            return Err(invalid(format!(
                "unsupported type '{other}' for field '{field}'"
            )));
        }
    };
    if ok {
        Ok(())
    } else {
        Err(invalid(format!(
            "field '{field}' must be of type '{}', got {}",
            expected.unwrap_or("any"),
            type_name(value),
        )))
    }
}

/// Human-readable JSON type name for error messages.
const fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

impl std::fmt::Debug for ToolRegistry<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolRegistry")
            .field("tools", &self.tools.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tool that is only its name.
    struct Named(&'static str);

    impl Tool for Named {
        fn name(&self) -> &'static str {
            self.0
        }

        fn description(&self) -> &'static str {
            "a test tool"
        }

        fn parameters_schema(&self) -> Value {
            serde_json::json!({"type": "object"})
        }

        fn execute(&self, _arguments: Value) -> Result<ToolOutput, Error> {
            Ok(ToolOutput::Ok(Value::Null))
        }
    }

    /// Takes a `count`, and what it's asked in words. Answers with the
    /// arguments it ran with.
    struct Worded;

    impl Tool for Worded {
        fn name(&self) -> &'static str {
            "worded"
        }

        fn description(&self) -> &'static str {
            "a test tool"
        }

        fn parameters_schema(&self) -> Value {
            serde_json::json!({
                "type": "object",
                "properties": {"count": {"type": "integer"}},
                "required": ["count"],
                "additionalProperties": false
            })
        }

        fn meant(&self, arguments: &Value) -> Option<Value> {
            // Never asked of what fits: 3 would be 4.
            let count = arguments.get("count")?;
            match count.as_str() {
                Some("two") => Some(serde_json::json!({"count": 2})),
                Some("lots") => Some(serde_json::json!({"count": null})),
                None => Some(serde_json::json!({"count": 4})),
                Some(_) => None,
            }
        }

        fn execute(&self, arguments: Value) -> Result<ToolOutput, Error> {
            Ok(ToolOutput::Ok(arguments))
        }
    }

    /// #1073: a call that can mean only one thing runs as what it means.
    /// One that fits the schema is never changed, and one whose meaning
    /// doesn't fit it is refused, as the model's own mistake.
    #[test]
    fn a_call_runs_as_it_was_meant_if_that_fits_the_schema() {
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(Worded));
        registry.register(Box::new(Named("plain")));
        let call = |name: &str, arguments| ToolCall {
            name: name.to_owned(),
            arguments,
        };
        for (given, ran) in [
            (
                serde_json::json!({"count": "two"}),
                serde_json::json!({"count": 2}),
            ),
            (
                serde_json::json!({"count": 3}),
                serde_json::json!({"count": 3}),
            ),
        ] {
            let asked = call("worded", given);
            assert!(registry.check(&asked).is_ok(), "{asked:?}");
            assert_eq!(registry.call(&asked).unwrap(), ToolOutput::Ok(ran));
        }
        // Told what's wrong with what it gave, not with what it meant.
        for (given, why) in [
            (serde_json::json!({"count": "lots"}), "got string"),
            (serde_json::json!({"count": "some"}), "got string"),
            (serde_json::json!({}), "missing required field: 'count'"),
        ] {
            let asked = call("worded", given);
            for refused in [
                registry.check(&asked).unwrap_err(),
                registry.call(&asked).unwrap_err(),
            ] {
                let said = refused.to_string();
                assert!(said.contains(why), "{said}");
            }
        }
        // A tool that says nothing of it takes only what fits.
        assert!(matches!(
            registry.check(&call("plain", serde_json::json!("text"))),
            Err(Error::InvalidArguments { .. })
        ));
    }

    fn listed(names: &[&'static str]) -> Vec<String> {
        let mut registry = ToolRegistry::new();
        for name in names {
            registry.register(Box::new(Named(name)));
        }
        registry
            .descriptions()
            .into_iter()
            .map(|description| description.name)
            .collect()
    }

    /// #883: the model is shown the tools in name order, whatever order
    /// they were registered in, so every run's request starts the same
    /// and a model server can reuse its cached prompt.
    #[test]
    fn the_tools_are_listed_in_name_order_however_they_were_registered() {
        // Ten names: a map's own order is sorted by chance once in 3.6 million.
        let sorted = [
            "browser_read",
            "memory_propose",
            "memory_read",
            "room_edit",
            "room_read",
            "run",
            "skill_read",
            "spawn_subagent",
            "web_fetch",
            "web_search",
        ];
        assert_eq!(listed(&sorted), sorted);
        let mut backwards = sorted;
        backwards.reverse();
        assert_eq!(listed(&backwards), sorted);
        assert_eq!(
            listed(&[
                "room_read",
                "web_fetch",
                "run",
                "spawn_subagent",
                "browser_read",
                "web_search",
                "memory_read",
                "skill_read",
                "room_edit",
                "memory_propose",
            ]),
            sorted
        );
        assert!(listed(&[]).is_empty());
    }
}
