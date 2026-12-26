use gateway_plugin_sdk::{
    ErrorCode, PluginFault,
    call::{
        host::*,
        model::{CanonicalEvent, ExecutionEvent, WirePayload},
        resources::{GroupEnsureRequest, GroupMembersChange, KeyEnsureRequest},
    },
    client::{HostClient, SessionError},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

pub const MODELS: [&str; 2] = ["gpt-6.3-astra", "gpt-6.2-astra"];

#[derive(Debug, Clone, Copy)]
pub struct Thresholds {
    pub normal: f64,
    pub suspect: f64,
}

impl Thresholds {
    pub fn parse(v: &Value) -> Result<Self, &'static str> {
        let read = |key: &str, default: &str| {
            v[key]
                .as_str()
                .unwrap_or(default)
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|p| (0.0..=1.0).contains(p))
                .ok_or("参考值必须在 0 到 1 之间")
        };
        let normal = read("normalTopP", "1.0")?;
        let suspect = read("suspectTopP", "0.98")?;
        if (normal - suspect).abs() < 1e-9 {
            return Err("两个参考值不能相同");
        }
        Ok(Self { normal, suspect })
    }
}

#[derive(Default, Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Measurement {
    pub status: String,
    pub top_p: Option<f64>,
    pub returned_model: Option<String>,
    pub source: Option<String>,
    pub http: Option<u16>,
}
impl Measurement {
    pub fn status(code: &str) -> Self {
        Self {
            status: code.into(),
            ..Default::default()
        }
    }
    pub fn failure(error: &PluginFault) -> Self {
        let kind = error
            .details
            .as_ref()
            .and_then(|v| v["kind"].as_str())
            .unwrap_or("");
        let code = match (error.http_status, kind, error.code) {
            (Some(401), _, _) | (_, "unauthorized", _) => "auth",
            (Some(403), _, _) | (_, _, ErrorCode::PermissionDenied | ErrorCode::Rejected) => {
                "denied"
            }
            (Some(429), _, _) | (_, "rate_limited" | "key_rate_limited", _) => "limited",
            (
                _,
                "no_available_provider" | "account_pool_quota_exhausted" | "quota_exhausted",
                _,
            ) => "unavailable",
            (Some(500..=599), _, _) | (_, _, ErrorCode::Upstream) => "upstream",
            (_, _, ErrorCode::Timeout) => "timeout",
            (_, _, ErrorCode::Capacity) => "busy",
            (_, _, ErrorCode::Unsupported | ErrorCode::InvalidInput) => "unsupported",
            _ => "error",
        };
        Self {
            http: error.http_status,
            ..Self::status(code)
        }
    }
}

#[derive(Default)]
struct Reading {
    measurement: Measurement,
    complete: bool,
    failed: bool,
    conflict: bool,
    invalid: bool,
    changed: bool,
    body: Vec<u8>,
}

impl Reading {
    fn json(&mut self, data: &Value, event: Option<&str>) {
        let kind = data["type"].as_str().or(event).unwrap_or("");
        if matches!(
            kind,
            "error" | "response.failed" | "response.incomplete" | "response.cancelled"
        ) || data.get("error").is_some_and(|v| !v.is_null())
        {
            self.failed = true;
            return;
        }
        let target = match kind {
            "response.created" | "response.in_progress" | "response.completed" => &data["response"],
            "" | "response" if data["object"] == "response" || data.get("top_p").is_some() => data,
            _ => return,
        };
        match target["status"].as_str() {
            Some("failed" | "incomplete" | "cancelled") => self.failed = true,
            Some("completed") => self.complete = true,
            _ => {}
        }
        if kind == "response.completed" {
            self.complete = true;
        }
        if let Some(name) = target["model"].as_str() {
            self.measurement.returned_model = Some(name.chars().take(96).collect());
        }
        let Some(value) = target.get("top_p").filter(|v| !v.is_null()) else {
            return;
        };
        if let Some(p) = value.as_f64().filter(|p| (0.0..=1.0).contains(p)) {
            if let Some(first) = self.measurement.top_p {
                self.conflict |= first != p;
            } else {
                self.measurement.top_p = Some(p);
                self.measurement.source =
                    Some(if kind.is_empty() { "response" } else { kind }.into());
            }
        } else {
            self.invalid = true;
        }
    }
    fn raw(&mut self, bytes: &[u8], event: Option<&str>) {
        if let Ok(v) = serde_json::from_slice(bytes) {
            self.json(&v, event);
        }
    }
    fn event(&mut self, ev: &ExecutionEvent) {
        for fact in &ev.facts {
            if matches!(fact, CanonicalEvent::Completed { .. }) {
                self.complete = true;
            }
        }
        if ev.host.as_ref().is_some_and(|h| h.middleware_transformed) {
            self.changed = true;
        }
        let Some(wire) = &ev.wire else {
            return;
        };
        match &wire.payload {
            WirePayload::Json { event, data, .. }
            | WirePayload::WebSocket {
                event,
                data: Some(data),
                ..
            } => self.json(data, event.as_deref()),
            WirePayload::WebSocket { event, message, .. } => self.raw(message, event.as_deref()),
            WirePayload::RawJson { body } => self.raw(body, None),
            WirePayload::RawBody { body } => {
                if self.body.len() + body.len() <= 1_048_576 {
                    self.body.extend_from_slice(body);
                } else {
                    self.invalid = true;
                }
            }
            WirePayload::RawSse { frame } => {
                if let Ok(frame) = std::str::from_utf8(frame) {
                    let event = frame
                        .lines()
                        .find_map(|l| l.strip_prefix("event:"))
                        .map(str::trim);
                    let payload = frame
                        .lines()
                        .filter_map(|l| l.strip_prefix("data:"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    self.raw(payload.as_bytes(), event);
                }
            }
        }
    }
    fn finish(mut self, refs: Thresholds) -> Measurement {
        let body = std::mem::take(&mut self.body);
        if !body.is_empty() {
            self.raw(&body, None);
        }
        self.measurement.status = if self.failed || !self.complete {
            "incomplete"
        } else if self.changed {
            "modified"
        } else if self.invalid {
            "invalid"
        } else if self.conflict {
            "conflict"
        } else if let Some(p) = self.measurement.top_p {
            if p == refs.normal {
                "normal"
            } else if p == refs.suspect {
                "suspect"
            } else {
                "other"
            }
        } else {
            "missing"
        }
        .into();
        self.measurement
    }
}

fn body(model: &str) -> Value {
    json!({"model":model,"stream":true,"store":false,"tools":[],
        "instructions":"Reply only with OK.","reasoning":{"effort":"high"},
        "input":[{"role":"user","content":[{"type":"input_text","text":"Reply only with OK."}]}]})
}

pub async fn runner(host: &HostClient, id: &str) -> Result<String, PluginFault> {
    const GROUP: &str = "astra-top-p-accounts";
    let group = host
        .ensure_group(GroupEnsureRequest {
            resource_key: GROUP.into(),
            name: "astra-top-p-internal".into(),
            color: "#137B72FF".into(),
            description: Some("Astra 手动快测专用".into()),
        })
        .await?;
    if !group.enabled {
        return Err(PluginFault::new(ErrorCode::Rejected, "group disabled"));
    }
    host.change_group_members(GroupMembersChange {
        resource_key: GROUP.into(),
        add: vec![id.into()],
        remove: Vec::new(),
    })
    .await?;
    let key = host
        .ensure_key(KeyEnsureRequest {
            resource_key: "astra-top-p-runner".into(),
            name: "astra-top-p-internal-key".into(),
            group_resource_keys: vec![GROUP.into()],
            max_concurrency: 3,
            requests_per_minute: 0,
            daily_limit_usd: "0".into(),
            weekly_limit_usd: "0".into(),
        })
        .await?;
    if !key.enabled {
        return Err(PluginFault::new(ErrorCode::Rejected, "key disabled"));
    }
    Ok(key.id)
}

fn invalid() -> PluginFault {
    PluginFault::new(ErrorCode::Fault, "invalid host response")
}

async fn read(
    host: &HostClient,
    stream: &str,
    refs: Thresholds,
) -> Result<Measurement, PluginFault> {
    let mut obs = Reading::default();
    loop {
        let r = host
            .call(
                MODEL_STREAM_READ,
                json!({"stream":stream,"maximum_bytes":1048576}),
                vec![],
            )
            .await
            .map_err(SessionError::into_plugin_fault)?;
        let info: ModelStreamReadResult =
            serde_json::from_value(r.result).map_err(|_| invalid())?;
        if !r.payload.is_empty() {
            let batch = ModelEventBatch::decode(&r.payload).map_err(|_| invalid())?;
            for event in &batch.events {
                obs.event(event);
            }
        }
        if info.end {
            return Ok(obs.finish(refs));
        }
    }
}

pub async fn run(
    host: &HostClient,
    account: &str,
    model: &str,
    key: String,
    refs: Thresholds,
) -> Result<Measurement, PluginFault> {
    let request = ModelExecuteRequest {
        client_key_id: Some(key),
        model: model.into(),
        protocol: "openai".into(),
        operation: ModelOperation::Generate,
        provider: Some("openai".into()),
        account_id: Some(account.into()),
        previous_response_id: None,
    };
    let r = host
        .call(
            MODEL_EXECUTE_STREAM,
            serde_json::to_value(request).map_err(|_| invalid())?,
            serde_json::to_vec(&body(model)).map_err(|_| invalid())?,
        )
        .await
        .map_err(SessionError::into_plugin_fault)?;
    let stream: ModelStreamResult = serde_json::from_value(r.result).map_err(|_| invalid())?;
    let result = tokio::time::timeout(Duration::from_secs(40), read(host, &stream.stream, refs))
        .await
        .unwrap_or_else(|_| Err(PluginFault::new(ErrorCode::Timeout, "probe timeout")));
    if result.is_err() {
        let _ = host
            .call(MODEL_STREAM_CLOSE, json!({"stream":stream.stream}), vec![])
            .await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use gateway_plugin_sdk::call::model::WireEvent;
    fn refs() -> Thresholds {
        Thresholds::parse(&json!({})).unwrap()
    }
    fn feed(parts: &[Value]) -> Measurement {
        let mut reader = Reading::default();
        for p in parts {
            reader.json(p, None);
        }
        reader.finish(refs())
    }
    #[test]
    fn request_omits_sampling_and_storage() {
        let b = body(MODELS[0]);
        assert!(b.get("top_p").is_none());
        assert_eq!(b["store"], false);
        assert_eq!(b["reasoning"]["effort"], "high");
    }
    #[test]
    fn known_and_unknown_values() {
        for (p, status) in [
            (1.0, "normal"),
            (0.98, "suspect"),
            (0.9799, "other"),
            (0.0, "other"),
            (1.01, "invalid"),
        ] {
            let m = feed(&[
                json!({"type":"response.created","response":{"top_p":p}}),
                json!({"type":"response.completed"}),
            ]);
            assert_eq!(m.status, status);
        }
    }
    #[test]
    fn missing_does_not_default_to_one() {
        assert_eq!(
            feed(&[json!({"type":"response.completed","response":{"output":[{"top_p":1}]}})])
                .status,
            "missing"
        );
    }
    #[test]
    fn failed_or_partial_stream_never_classified() {
        let start = json!({"type":"response.created","response":{"top_p":0.98}});
        assert_eq!(feed(std::slice::from_ref(&start)).status, "incomplete");
        assert_eq!(
            feed(&[start, json!({"type":"response.failed"})]).status,
            "incomplete"
        );
    }
    #[test]
    fn conflicting_samples() {
        assert_eq!(
            feed(&[
                json!({"type":"response.in_progress","response":{"top_p":1}}),
                json!({"type":"response.completed","response":{"top_p":0.98}})
            ])
            .status,
            "conflict"
        );
    }
    #[test]
    fn sdk_wire_roundtrip() {
        let mut reader = Reading::default();
        let events=vec![ExecutionEvent{facts:vec![],host:None,wire:Some(WireEvent{protocol:"openai".into(),
            payload:WirePayload::RawSse{frame:b"event: response.completed\ndata: {\"response\":{\"top_p\":0.98,\"model\":\"model-a\"}}\n\n".to_vec()}})}];
        let buf = ModelEventBatch { events }.encode().unwrap();
        for event in &ModelEventBatch::decode(&buf).unwrap().events {
            reader.event(event);
        }
        let m = reader.finish(refs());
        assert_eq!(m.status, "suspect");
        assert_eq!(m.returned_model.as_deref(), Some("model-a"));
    }
    #[test]
    fn websocket_and_config() {
        let mut r = Reading::default();
        r.event(&ExecutionEvent {
            facts: vec![],
            host: None,
            wire: Some(WireEvent {
                protocol: "openai".into(),
                payload: WirePayload::WebSocket {
                    event: None,
                    data: None,
                    message: br#"{"type":"response.completed","response":{"top_p":0.7}}"#.to_vec(),
                },
            }),
        });
        assert_eq!(
            r.finish(Thresholds::parse(&json!({"suspectTopP":"0.7"})).unwrap())
                .status,
            "suspect"
        );
        assert!(Thresholds::parse(&json!({"suspectTopP":"1"})).is_err());
        assert!(Thresholds::parse(&json!({"normalTopP":"NaN"})).is_err());
    }
    #[test]
    fn error_not_suspect() {
        let mut e = PluginFault::new(ErrorCode::Capacity, "");
        e.details = Some(json!({"kind":"no_available_provider"}));
        assert_eq!(Measurement::failure(&e).status, "unavailable");
        e.http_status = Some(429);
        assert_eq!(Measurement::failure(&e).status, "limited");
    }
}
