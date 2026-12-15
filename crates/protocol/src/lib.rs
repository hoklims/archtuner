//! Transport MCP stdio natif. Le service reste propriétaire de l’état durable.
#![forbid(unsafe_code)]
mod contract;
mod session;
mod transport;

use serde_json::{Value, json};
use std::io;
use std::sync::Arc;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Fault {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

/// Les appels retournent les données applicatives brutes, sans enveloppe MCP.
/// Les travaux de longue durée sont enregistrés par le service puis suivis via arch_job.
pub trait Backend: Send + Sync + 'static {
    fn call(&self, name: &str, args: Value) -> Result<Value, Fault>;
    /// Lecture rapide du dernier numéro de séquence confirmé, zéro si journal vide.
    fn latest(&self) -> u64;
}

/// Un processus sert un projet. Le client ferme stdin pour arrêter le serveur.
pub fn serve(backend: Arc<dyn Backend>) -> io::Result<()> {
    transport::run(
        backend,
        io::BufReader::new(io::stdin()),
        io::stdout().lock(),
    )
}

const MODERN: &str = "2026-07-28";
const LEGACY: &str = "2025-11-25";
const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const CAPS_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const INFO_KEY: &str = "io.modelcontextprotocol/clientInfo";
const SERVER_KEY: &str = "io.modelcontextprotocol/serverInfo";
const SUB_KEY: &str = "io.modelcontextprotocol/subscriptionId";

fn server_info() -> Value {
    json!({"name":"archtuner","version":env!("CARGO_PKG_VERSION")})
}
fn capabilities() -> Value {
    json!({"tools":{},"resources":{"subscribe":true}})
}

struct RpcError {
    code: i32,
    message: &'static str,
    data: Option<Value>,
}
fn rpc(code: i32, message: &'static str) -> RpcError {
    RpcError {
        code,
        message,
        data: None,
    }
}
fn bad_params() -> RpcError {
    rpc(-32602, "Invalid params")
}
fn internal() -> RpcError {
    rpc(-32603, "Internal error")
}

fn failure(id: Value, error: RpcError) -> Value {
    let mut body = json!({"code":error.code,"message":error.message});
    if let Some(data) = error.data {
        body["data"] = data;
    }
    if id.is_null() {
        json!({"jsonrpc":"2.0","error":body})
    } else {
        json!({"jsonrpc":"2.0","id":id,"error":body})
    }
}
fn response(id: Value, modern: bool, result: Result<Value, RpcError>) -> Value {
    let mut result = match result {
        Err(err) => return failure(id, err),
        Ok(body) => body,
    };
    if modern {
        // MCP 2026-07-28: clients use the discovery cache fields when
        // decoding the response. No sharing and no reuse across calls.
        if [
            "supportedVersions",
            "tools",
            "resources",
            "resourceTemplates",
            "contents",
        ]
        .iter()
        .any(|key| result.get(*key).is_some())
        {
            result["ttlMs"] = json!(0);
            result["cacheScope"] = json!("private");
        }
        result["resultType"] = json!("complete");
        result["_meta"][SERVER_KEY] = server_info();
    } else {
        result
            .as_object_mut()
            .expect("MCP result object")
            .remove("resultType");
    }
    json!({"jsonrpc":"2.0","id":id,"result":result})
}

struct Call {
    name: String,
    args: Value,
    resource: bool,
}
impl Call {
    fn execute(self, backend: &dyn Backend) -> Result<Value, RpcError> {
        let uri = self.resource.then(|| self.args["uri"].clone());
        let data = backend.call(&self.name, self.args);
        if let Some(uri) = uri {
            let data = data.map_err(|e| match e.code.as_str() {
                "INTERNAL" | "INTERNAL_ERROR" | "IO" | "IO_ERROR" => internal(),
                _ => bad_params(),
            })?;
            let kind = uri
                .as_str()
                .and_then(contract::resource_kind)
                .ok_or_else(bad_params)?;
            if data["kind"] != kind {
                return Err(internal());
            }
            let wrapped = json!({"ok":true,"data":data});
            validate_output("arch_read", &wrapped)?;
            return Ok(
                json!({"contents":[{"uri":uri,"mimeType":"application/json","text":wrapped["data"]["artifact"].to_string()}]}),
            );
        }
        tool_result(&self.name, data)
    }
}

fn validate_output(name: &str, wrapped: &Value) -> Result<(), RpcError> {
    let schema = &contract::tool(name).ok_or_else(internal)?["outputSchema"];
    if contract::matches_schema(schema, wrapped) {
        Ok(())
    } else {
        Err(internal())
    }
}

fn tool_result(name: &str, data: Result<Value, Fault>) -> Result<Value, RpcError> {
    let is_error = data.is_err();
    let wrapped = match data {
        Ok(value) => json!({"ok":true,"data":value}),
        Err(e) => {
            json!({"ok":false,"error":{"code":e.code,"message":e.message,"retryable":e.retryable}})
        }
    };
    validate_output(name, &wrapped)?;
    Ok(json!({
        "isError":is_error,
        "content":[{"type":"text","text":wrapped.to_string()}],
        "structuredContent":wrapped
    }))
}

#[cfg(test)]
mod tests;
