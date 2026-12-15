//! Validateur du vocabulaire utilisé dans le catalogue embarqué.
//! Il ne prétend pas interpréter des schémas arbitraires du client.
use serde_json::Value;
use std::sync::LazyLock;

pub const SIGNALS: &str = "arch://local/signals";
const ID: &str = "^[a-zA-Z0-9._-]+$";
const URI: &str = "^arch://local/(signals|(snapshot|search|verification)/[a-zA-Z0-9._-]+)$";

pub static CATALOG: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../tools-list.json"))
        .expect("catalogue MCP embarqué illisible")
});

pub fn tool(name: &str) -> Option<&'static Value> {
    CATALOG["tools"]
        .as_array()?
        .iter()
        .find(|t| t["name"] == name)
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

pub fn resource_kind(uri: &str) -> Option<&str> {
    if uri == SIGNALS {
        return Some("signals");
    }
    let (kind, id) = uri.strip_prefix("arch://local/")?.split_once('/')?;
    (matches!(kind, "snapshot" | "search" | "verification") && identifier(id)).then_some(kind)
}

pub fn matches_schema(schema: &Value, value: &Value) -> bool {
    if !schema.is_object()
        || schema.get("const").is_some_and(|c| c != value)
        || schema["enum"]
            .as_array()
            .is_some_and(|choices| !choices.contains(value))
    {
        return false;
    }
    if let Some(alts) = schema["anyOf"].as_array()
        && !alts.iter().any(|alt| matches_schema(alt, value))
    {
        return false;
    }
    if let Some(alts) = schema["oneOf"].as_array()
        && alts
            .iter()
            .filter(|alt| matches_schema(alt, value))
            .take(2)
            .count()
            != 1
    {
        return false;
    }
    match schema["type"].as_str() {
        None => {
            schema.get("const").is_some()
                || schema.get("anyOf").is_some()
                || schema.get("oneOf").is_some()
        }
        Some("object") => {
            let Some(obj) = value.as_object() else {
                return false;
            };
            if let Some(required) = schema["required"].as_array()
                && !required
                    .iter()
                    .all(|k| k.as_str().is_some_and(|k| obj.contains_key(k)))
            {
                return false;
            }
            obj.iter()
                .all(|(key, v)| match schema["properties"].get(key) {
                    Some(child) => matches_schema(child, v),
                    None => schema["additionalProperties"] != false,
                })
        }
        Some("array") => value.as_array().is_some_and(|items| {
            items.len() as u64 <= schema["maxItems"].as_u64().unwrap_or(u64::MAX)
                && items.iter().all(|v| matches_schema(&schema["items"], v))
        }),
        Some("string") => value.as_str().is_some_and(|s| {
            let n = s.chars().count() as u64;
            n >= schema["minLength"].as_u64().unwrap_or(0)
                && n <= schema["maxLength"].as_u64().unwrap_or(u64::MAX)
                && match schema["pattern"].as_str() {
                    None => true,
                    Some(ID) => identifier(s),
                    Some(URI) => resource_kind(s).is_some(),
                    _ => false,
                }
        }),
        Some("integer") => value.as_i64().is_some_and(|n| {
            n >= schema["minimum"].as_i64().unwrap_or(i64::MIN)
                && n <= schema["maximum"].as_i64().unwrap_or(i64::MAX)
        }),
        Some("boolean") => value.is_boolean(),
        Some("null") => value.is_null(),
        _ => false,
    }
}

pub fn validate_input(tool: &Value, args: &Value) -> Result<(), &'static str> {
    if !matches_schema(&tool["inputSchema"], args) {
        return Err(
            "Arguments incompatibles avec inputSchema. Vérifier les champs, les types et les bornes.",
        );
    }
    if tool["name"] == "arch_finish"
        && (args["outcome"] == "abandon") != args["verification_job_id"].is_null()
    {
        return Err("verification_job_id doit être non nul pour submit et nul pour abandon.");
    }
    Ok(())
}
