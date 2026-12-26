mod probe;
use gateway_plugin_sdk::{
    CallBudgets, ErrorCode, PluginFault, Stage,
    call::{data::QuotaFactsQuery, host::*, management::*},
    client::{
        HostClient, PluginBuilder, PluginSession, SessionConfig, SessionError, TypedCall,
        TypedReply,
    },
};
use probe::{MODELS, Measurement, Thresholds};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Mutex as AsyncMutex;

const MANIFEST: &[u8] = include_bytes!("../../plugin.json");
const JSON: &str = "application/json";
const NS: &str = "astra_top_p";

fn registration() -> ManagementRegistration {
    ManagementRegistration {
        routes: [("GET", "api/status"), ("POST", "api/check")]
            .into_iter()
            .map(|(method, path)| ManagementRoute {
                method: method.into(),
                path: path.into(),
                request_content_types: if method == "POST" {
                    vec![JSON.into()]
                } else {
                    vec![]
                },
                response_content_types: vec![JSON.into()],
            })
            .collect(),
        resources: ["web/index.html", "web/app.css", "web/app.js"]
            .into_iter()
            .map(|path| ManagementResource {
                path: path.into(),
                public: false,
            })
            .collect(),
        pages: vec![ManagementPage {
            id: "astra-top-p".into(),
            title: "Astra 快速检测".into(),
            description: Some("按账号测量响应 top_p，支持手动批量检测".into()),
            entry: "web/index.html".into(),
            icon: None,
        }],
        callbacks: vec![],
    }
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
fn bad() -> PluginFault {
    PluginFault::new(ErrorCode::Fault, "invalid host data")
}

#[derive(Serialize)]
struct Account {
    id: String,
    name: String,
    plan: String,
    state: String,
}
async fn accounts(host: &HostClient) -> Result<Vec<Account>, PluginFault> {
    let mut result = vec![];
    let mut cursor = None;
    for _ in 0..50 {
        let request = AuthListRequest {
            provider_id: Some("openai".into()),
            cursor,
            limit: 100,
        };
        let r = host
            .call(
                AUTH_LIST,
                json!({}),
                serde_json::to_vec(&request).map_err(|_| bad())?,
            )
            .await
            .map_err(SessionError::into_plugin_fault)?;
        let page: AuthListResult = serde_json::from_slice(&r.payload).map_err(|_| bad())?;
        for a in page.accounts {
            if a.provider_id != "openai" {
                continue;
            }
            let state = if !a.enabled {
                "disabled"
            } else if a.credential_state != "ready" {
                "credential"
            } else {
                "enabled"
            };
            let name = a.email.filter(|s| !s.trim().is_empty()).unwrap_or(a.name);
            result.push(Account {
                id: a.account_id,
                name: name.chars().take(160).collect(),
                plan: a.plan_type.unwrap_or_default().chars().take(48).collect(),
                state: state.into(),
            });
        }
        cursor = page.next_cursor.filter(|s| !s.is_empty());
        if cursor.is_none() {
            return Ok(result);
        }
    }
    Err(bad())
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Record {
    id: String,
    model: String,
    time: i64,
    elapsed_ms: u64,
    #[serde(flatten)]
    result: Measurement,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    id: String,
    model: String,
}
#[derive(Default, Serialize, Deserialize)]
struct History {
    records: Vec<Record>,
}

async fn load(host: &HostClient) -> Result<(History, Option<u64>), PluginFault> {
    let r = host
        .call(STATE_GET, json!({"namespace":NS,"key":"history"}), vec![])
        .await
        .map_err(SessionError::into_plugin_fault)?;
    let data: StateGetResult = serde_json::from_value(r.result).map_err(|_| bad())?;
    if let Some(row) = data.record {
        Ok((
            serde_json::from_value(row.value).map_err(|_| bad())?,
            Some(row.version),
        ))
    } else {
        Ok((History::default(), None))
    }
}
async fn save(host: &HostClient, record: &Record) -> Result<(), PluginFault> {
    for _ in 0..3 {
        let (mut history, version) = load(host).await?;
        history.records.insert(0, record.clone());
        history.records.truncate(300);
        while serde_json::to_vec(&history).map_err(|_| bad())?.len() > 230_000 {
            history.records.pop();
        }
        let params = StatePutRequest {
            namespace: NS.into(),
            key: "history".into(),
            value: json!(history),
            expected_version: version,
        };
        match host
            .call(STATE_PUT, json!(params), vec![])
            .await
            .map_err(SessionError::into_plugin_fault)
        {
            Ok(_) => return Ok(()),
            Err(e) if e.code == ErrorCode::Conflict => continue,
            Err(e) => return Err(e),
        }
    }
    Err(bad())
}

struct App {
    refs: Thresholds,
    active: Mutex<HashSet<String>>,
    writes: AsyncMutex<()>,
    resources: AsyncMutex<()>,
}
struct Slot<'a>(&'a App, String);
impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.active.lock().unwrap().remove(&self.1);
    }
}
impl App {
    fn acquire(&self, id: &str) -> Option<Slot<'_>> {
        let mut keys = self.active.lock().unwrap();
        if keys.len() >= 3 || !keys.insert(id.into()) {
            return None;
        }
        Some(Slot(self, id.into()))
    }
    async fn check(&self, host: &HostClient, input: &Input) -> Result<Measurement, PluginFault> {
        let quota = host
            .quota_details(QuotaFactsQuery {
                account_id: input.id.clone(),
            })
            .await;
        if let Ok(q) = quota
            && q.limit_reached
            && !q.credits.is_some_and(|c| c.has_credits)
            && q.windows
                .iter()
                .any(|w| w.limit_reached && w.reset_at_ms.is_some_and(|t| t > now()))
        {
            return Ok(Measurement::status("quota"));
        }
        let key = {
            let _guard = self.resources.lock().await;
            probe::runner(host, &input.id).await?
        };
        probe::run(host, &input.id, &input.model, key, self.refs).await
    }
    async fn route(&self, call: TypedCall<ManagementRequest>) -> (u16, Value) {
        let host = &call.host;
        if !call.request.query.is_empty() {
            return fail(400, "不支持查询参数");
        }
        let path = call.request.path.trim_start_matches('/');
        if !matches!(
            (call.request.method.as_str(), path),
            ("GET", "api/status") | ("POST", "api/check")
        ) {
            return fail(404, "未知操作");
        }
        let Ok(list) = accounts(host).await else {
            return fail(502, "CPRS 账号列表读取失败，请检查宿主版本与插件授权");
        };
        if path == "api/status" {
            let Ok((history, _)) = load(host).await else {
                return fail(502, "无法读取插件历史记录");
            };
            return (
                200,
                json!({"accounts":list,"records":history.records,"normal":self.refs.normal,"suspect":self.refs.suspect,"models":MODELS}),
            );
        }
        if call.payload.len() > 1024 {
            return fail(400, "请求过长");
        }
        let Ok(input) = serde_json::from_slice::<Input>(&call.payload) else {
            return fail(400, "请选择账号和模型");
        };
        if !MODELS.contains(&input.model.as_str()) {
            return fail(400, "不支持该模型");
        }
        let Some(a) = list.iter().find(|a| a.id == input.id) else {
            return fail(404, "账号已移除，请刷新");
        };
        let Some(_slot) = self.acquire(&a.id) else {
            return fail(409, "该账号正在检测或已达到 3 个并发上限");
        };
        let start = Instant::now();
        let result = if a.state != "enabled" {
            Measurement::status(&a.state)
        } else {
            match tokio::time::timeout(Duration::from_secs(60), self.check(host, &input)).await {
                Ok(Ok(m)) => m,
                Ok(Err(e)) => Measurement::failure(&e),
                Err(_) => Measurement::status("timeout"),
            }
        };
        let record = Record {
            id: input.id,
            model: input.model,
            time: now(),
            elapsed_ms: start.elapsed().as_millis() as u64,
            result,
        };
        let _guard = self.writes.lock().await;
        let saved = save(host, &record).await.is_ok();
        (200, json!({"record":record,"saved":saved}))
    }
}
fn fail(status: u16, message: &str) -> (u16, Value) {
    (status, json!({"message":message}))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut session = PluginSession::accept(
        tokio::io::stdin(),
        tokio::io::stdout(),
        SessionConfig::default(),
    )
    .await?;
    let manifest = gateway_plugin_sdk::Manifest::from_author_slice(MANIFEST)?;
    if session.handshake().plugin_id != "local.astra-top-p"
        || session.handshake().contributes != manifest.contributes
    {
        return Err(SessionError::Handshake.into());
    }
    let app = Arc::new(App {
        refs: Thresholds::parse(&session.handshake().configuration)
            .map_err(std::io::Error::other)?,
        active: Mutex::default(),
        writes: AsyncMutex::default(),
        resources: AsyncMutex::default(),
    });
    let plugin = PluginBuilder::from_json(MANIFEST)?
        .management(registration(), move |call| {
            let app = Arc::clone(&app);
            async move {
                let (status, body) = app.route(call).await;
                Ok(TypedReply::new(ManagementResponse {
                    status,
                    content_type: JSON.into(),
                    headers: vec![],
                })
                .with_payload(serde_json::to_vec(&body).map_err(|_| bad())?))
            }
        })?
        .build()?;
    session.set_call_budgets(CallBudgets::from([(Stage::Management, 100_000)]))?;
    session.run(plugin).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standalone() {
        gateway_plugin_sdk::Manifest::from_author_slice(MANIFEST).unwrap();
        let v: Value = serde_json::from_slice(MANIFEST).unwrap();
        assert_eq!(v["contributes"], json!({"management":{"version":2}}));
        assert_eq!(registration().routes.len(), 2);
    }
    #[test]
    fn slots() {
        let app = App {
            refs: Thresholds::parse(&json!({})).unwrap(),
            active: Mutex::default(),
            writes: AsyncMutex::default(),
            resources: AsyncMutex::default(),
        };
        let a = app.acquire("a").unwrap();
        assert!(app.acquire("a").is_none());
        let _b = app.acquire("b").unwrap();
        let _c = app.acquire("c").unwrap();
        assert!(app.acquire("d").is_none());
        drop(a);
        assert!(app.acquire("d").is_some());
    }
}
