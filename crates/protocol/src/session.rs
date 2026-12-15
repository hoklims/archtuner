use super::*;
use contract::SIGNALS;

#[derive(Default, Copy, Clone, PartialEq, Eq)]
enum Profile {
    #[default]
    New,
    Modern,
    Initializing,
    Legacy,
}

struct Subscription {
    id: Value,
    sequence: Option<u64>,
}

#[derive(Default)]
pub(crate) struct Session {
    profile: Profile,
    watches: Vec<Subscription>,
    legacy_watch: Option<u64>,
}

pub(crate) enum Action {
    Write(Value),
    Run(Value, Call),
    None,
}

fn implementation(v: &Value) -> bool {
    v["name"].is_string() && v["version"].is_string()
}

fn validate_metadata(meta: &Value) -> Result<(), RpcError> {
    let version = meta[VERSION_KEY].as_str().ok_or_else(bad_params)?;
    if version != MODERN {
        return Err(RpcError {
            code: -32022,
            message: "Unsupported protocol version",
            data: Some(json!({"supported":[MODERN,LEGACY],"requested":version})),
        });
    }
    if !meta[CAPS_KEY].is_object() || meta.get(INFO_KEY).is_some_and(|v| !implementation(v)) {
        return Err(bad_params());
    }
    Ok(())
}

pub(crate) fn valid_envelope(msg: &Value) -> bool {
    msg["jsonrpc"] == "2.0"
        && msg["method"].is_string()
        && msg.get("result").is_none()
        && msg.get("error").is_none()
}
pub(crate) fn cancellation(msg: &Value) -> Option<&Value> {
    if valid_envelope(msg) && msg.get("id").is_none() && msg["method"] == "notifications/cancelled"
    {
        msg["params"]
            .get("requestId")
            .filter(|v| v.is_number() || v.is_string())
    } else {
        None
    }
}

impl Session {
    pub fn modern(&self) -> bool {
        self.profile == Profile::Modern
    }
    pub fn watching(&self) -> bool {
        self.legacy_watch.is_some() || self.watches.iter().any(|w| w.sequence.is_some())
    }
    pub fn cancel(&mut self, id: &Value) {
        self.watches.retain(|w| w.id != *id);
    }

    pub fn incoming(&mut self, msg: Value, backend: &dyn Backend) -> Action {
        if !valid_envelope(&msg) {
            let id = msg
                .get("id")
                .filter(|v| v.is_number() || v.is_string())
                .cloned()
                .unwrap_or(Value::Null);
            return Action::Write(failure(id, rpc(-32600, "Invalid request")));
        }
        let method = msg["method"].as_str().expect("checked above");
        let Some(id) = msg.get("id") else {
            if let Some(id) = cancellation(&msg) {
                self.cancel(id);
            }
            if self.profile == Profile::Initializing
                && method == "notifications/initialized"
                && msg.get("params").is_none_or(Value::is_object)
            {
                self.profile = Profile::Legacy;
            }
            return Action::None;
        };
        if !(id.is_number() || id.is_string()) || self.watches.iter().any(|w| w.id == *id) {
            return Action::Write(failure(
                Value::Null,
                rpc(-32600, "Invalid or duplicate request ID"),
            ));
        }
        let empty = json!({});
        let params = msg.get("params").unwrap_or(&empty);
        self.request(id, method, params, backend)
            .unwrap_or_else(|e| Action::Write(failure(id.clone(), e)))
    }

    fn request(
        &mut self,
        id: &Value,
        method: &str,
        p: &Value,
        backend: &dyn Backend,
    ) -> Result<Action, RpcError> {
        if !p.is_object() || p.get("_meta").is_some_and(|v| !v.is_object()) {
            return Err(bad_params());
        }
        if method == "initialize" {
            if self.profile != Profile::New
                || p["_meta"].get(VERSION_KEY).is_some()
                || !p["protocolVersion"].is_string()
                || !p["capabilities"].is_object()
                || !implementation(&p["clientInfo"])
            {
                return Err(bad_params());
            }
            self.profile = Profile::Initializing;
            return Ok(Action::Write(response(
                id.clone(),
                false,
                Ok(json!({
                    "protocolVersion":LEGACY,"serverInfo":server_info(),"capabilities":capabilities()
                })),
            )));
        }
        match self.profile {
            Profile::New | Profile::Modern => {
                validate_metadata(&p["_meta"])?;
                self.profile = Profile::Modern;
            }
            Profile::Initializing if method != "ping" => {
                return Err(rpc(-32600, "Expected notifications/initialized"));
            }
            Profile::Initializing | Profile::Legacy => {
                if p["_meta"].get(VERSION_KEY).is_some() || p["_meta"].get(CAPS_KEY).is_some() {
                    return Err(bad_params());
                }
            }
        }
        let value = match method {
            "server/discover" if self.modern() => json!({
                "supportedVersions":[MODERN,LEGACY],"capabilities":capabilities()
            }),
            "ping" => json!({}),
            "tools/list" | "resources/list" | "resources/templates/list" => {
                if p.get("cursor").is_some() {
                    return Err(rpc(-32602, "Invalid cursor"));
                }
                match method {
                    "tools/list" => contract::CATALOG.clone(),
                    "resources/list" => json!({"resources":[{
                        "uri":SIGNALS,"name":"signals","mimeType":"application/json",
                        "description":"Position courante du journal local."
                    }]}),
                    _ => json!({"resourceTemplates":[]}),
                }
            }
            "tools/call" => {
                let name = p["name"].as_str().ok_or_else(bad_params)?;
                let tool = contract::tool(name).ok_or_else(|| rpc(-32602, "Unknown tool"))?;
                let args = p.get("arguments").cloned().unwrap_or_else(|| json!({}));
                if !args.is_object() {
                    return Err(bad_params());
                }
                if let Err(message) = contract::validate_input(tool, &args) {
                    tool_result(
                        name,
                        Err(Fault {
                            code: "INVALID_ARGUMENT".into(),
                            message: message.into(),
                            retryable: false,
                        }),
                    )?
                } else {
                    return Ok(Action::Run(
                        id.clone(),
                        Call {
                            name: name.to_owned(),
                            args,
                            resource: false,
                        },
                    ));
                }
            }
            "resources/read" => {
                let uri = p["uri"].as_str().ok_or_else(bad_params)?;
                contract::resource_kind(uri).ok_or_else(bad_params)?;
                return Ok(Action::Run(
                    id.clone(),
                    Call {
                        name: "arch_read".to_owned(),
                        args: json!({"uri":uri}),
                        resource: true,
                    },
                ));
            }
            "subscriptions/listen" if self.modern() => {
                return self.listen(id, &p["notifications"], backend);
            }
            "resources/subscribe" | "resources/unsubscribe" if !self.modern() => {
                if p["uri"] != SIGNALS {
                    return Err(bad_params());
                }
                self.legacy_watch = (method == "resources/subscribe").then(|| backend.latest());
                json!({})
            }
            _ => return Err(rpc(-32601, "Method not found")),
        };
        Ok(Action::Write(response(
            id.clone(),
            self.modern(),
            Ok(value),
        )))
    }

    fn listen(
        &mut self,
        id: &Value,
        filter: &Value,
        backend: &dyn Backend,
    ) -> Result<Action, RpcError> {
        if !filter.is_object()
            || [
                "toolsListChanged",
                "promptsListChanged",
                "resourcesListChanged",
            ]
            .iter()
            .any(|k| filter.get(*k).is_some_and(|v| !v.is_boolean()))
        {
            return Err(bad_params());
        }
        if self.watches.len() >= 64 {
            return Err(rpc(-32602, "Too many subscriptions"));
        }
        let subscribe = if let Some(list) = filter.get("resourceSubscriptions") {
            let list = list.as_array().ok_or_else(bad_params)?;
            if !list.iter().all(Value::is_string) {
                return Err(bad_params());
            }
            list.iter().any(|uri| uri == SIGNALS)
        } else {
            false
        };
        let accepted = if subscribe {
            json!({"resourceSubscriptions":[SIGNALS]})
        } else {
            json!({})
        };
        self.watches.push(Subscription {
            id: id.clone(),
            sequence: subscribe.then(|| backend.latest()),
        });
        Ok(Action::Write(
            json!({"jsonrpc":"2.0","method":"notifications/subscriptions/acknowledged",
            "params":{"_meta":{(SUB_KEY):id},"notifications":accepted}}),
        ))
    }

    pub fn updates(&mut self, seq: u64) -> Vec<Value> {
        let mut result = Vec::new();
        let method = "notifications/resources/updated";
        if let Some(last) = &mut self.legacy_watch
            && *last != seq
        {
            *last = seq;
            result.push(json!({"jsonrpc":"2.0","method":method,"params":{"uri":SIGNALS}}));
        }
        for watch in &mut self.watches {
            if let Some(last) = &mut watch.sequence
                && *last != seq
            {
                *last = seq;
                result.push(json!({"jsonrpc":"2.0","method":method,
                    "params":{"uri":SIGNALS,"_meta":{(SUB_KEY):watch.id}}}));
            }
        }
        result
    }

    pub fn finish(self) -> impl Iterator<Item = Value> {
        self.watches.into_iter().map(|w| {
            let body = json!({"_meta":{(SUB_KEY):w.id}});
            response(w.id, true, Ok(body))
        })
    }
}
