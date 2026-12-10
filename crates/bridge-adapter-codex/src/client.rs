//! App-server client pinned to the installed, schema-checked CLI.
//! Local-operator execution methods are separate from read-only inspection.
use bridge_core::workspace::WorkspaceRoot;
use bridge_protocol::{BridgeError, ErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};

pub const SUPPORTED_VERSION: &str = "codex-cli 0.173.0";
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;
const MAX_NOTIFICATIONS: usize = 128;
fn protocol() -> BridgeError {
    BridgeError::new(
        ErrorCode::IncompatibleProtocol,
        "Unexpected app-server protocol data",
    )
}
fn disconnected() -> BridgeError {
    BridgeError::new(
        ErrorCode::AdapterUnavailable,
        "App-server disconnected or could not start",
    )
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub user_agent: String,
    pub platform_os: String,
    pub platform_family: String,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadHeader {
    pub id: String,
    pub cwd: String,
    pub model_provider: String,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPage {
    pub data: Vec<ThreadHeader>,
    pub next_cursor: Option<String>,
}

type ReviewIo<R, W> = (tokio::io::Chain<std::io::Cursor<Vec<u8>>, BufReader<R>>, W);

pub struct ReadOnlyClient<R, W> {
    reader: BufReader<R>,
    writer: W,
    next_id: u64,
    timeout: Duration,
    healthy: bool,
    initialized: bool,
    backlog: Vec<Value>,
    backlog_bytes: usize,
    local_thread: Option<String>,
}
impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> ReadOnlyClient<R, W> {
    pub fn new(reader: R, writer: W, timeout: Duration) -> Self {
        Self {
            reader: BufReader::new(reader),
            writer,
            next_id: 1,
            timeout,
            healthy: true,
            initialized: false,
            backlog: Vec::new(),
            backlog_bytes: 0,
            local_thread: None,
        }
    }
    async fn write(&mut self, value: &Value) -> Result<(), BridgeError> {
        let mut bytes = serde_json::to_vec(value).map_err(|_| protocol())?;
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(protocol());
        }
        bytes.push(b'\n');
        self.writer
            .write_all(&bytes)
            .await
            .map_err(|_| disconnected())?;
        self.writer.flush().await.map_err(|_| disconnected())
    }
    async fn frame(&mut self) -> Result<Value, BridgeError> {
        let mut bytes = Vec::new();
        loop {
            let available = self.reader.fill_buf().await.map_err(|_| disconnected())?;
            if available.is_empty() {
                return Err(disconnected());
            }
            let end = available.iter().position(|b| *b == b'\n');
            let take = end.map(|i| i + 1).unwrap_or(available.len());
            if bytes.len() + take > MAX_FRAME_BYTES {
                return Err(protocol());
            }
            bytes.extend_from_slice(&available[..take]);
            self.reader.consume(take);
            if end.is_some() {
                break;
            }
        }
        serde_json::from_slice(&bytes).map_err(|_| protocol())
    }
    async fn exchange(&mut self, method: &str, params: Value) -> Result<Value, BridgeError> {
        self.exchange_mode(method, params, false).await
    }
    async fn exchange_mode(
        &mut self,
        method: &str,
        params: Value,
        preserve_events: bool,
    ) -> Result<Value, BridgeError> {
        if !self.healthy {
            return Err(disconnected());
        }
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).ok_or_else(protocol)?;
        // Cancellation (including dropping this future) poisons the connection.
        // Resuming a partially consumed frame or replaying an uncertain call is unsafe.
        self.healthy = false;
        let deadline = self.timeout;
        let result = tokio::time::timeout(deadline, async {
            self.write(&json!({"id":id,"method":method,"params":params}))
                .await?;
            for _ in 0..=MAX_NOTIFICATIONS {
                let frame = self.frame().await?;
                let object = frame.as_object().ok_or_else(protocol)?;
                if let Some(method) = object.get("method") {
                    let method = method.as_str().ok_or_else(protocol)?;
                    if preserve_events {
                        if object.contains_key("result") || object.contains_key("error") {
                            return Err(protocol());
                        }
                        self.backlog_bytes +=
                            serde_json::to_vec(&frame).map_err(|_| protocol())?.len() + 1;
                        if self.backlog.len() >= MAX_NOTIFICATIONS
                            || self.backlog_bytes > MAX_FRAME_BYTES
                        {
                            return Err(protocol());
                        }
                        self.backlog.push(frame);
                        continue;
                    }
                    if object.contains_key("id") {
                        let request_id = &object["id"];
                        if !(request_id.is_string() || request_id.is_i64() || request_id.is_u64()) {
                            return Err(protocol());
                        }
                        // Read-only inspection must never prompt for execution. Known
                        // requests receive native cancel/deny, then the connection closes.
                        let response = super::approvals::deny_unhandled(method, request_id.clone());
                        self.write(&response).await?;
                        return Err(BridgeError::new(
                            ErrorCode::ApprovalRequired,
                            "Unexpected native request during read-only inspection",
                        ));
                    }
                    if object.contains_key("result") || object.contains_key("error") {
                        return Err(protocol());
                    }
                    continue;
                }
                if object.get("id") != Some(&json!(id)) {
                    return Err(protocol());
                }
                if object.contains_key("result") == object.contains_key("error") {
                    return Err(protocol());
                }
                if object.contains_key("error") {
                    return Err(BridgeError::new(
                        ErrorCode::AdapterUnavailable,
                        "Native request failed; raw server error withheld",
                    ));
                }
                return Ok(object["result"].clone());
            }
            Err(protocol())
        })
        .await
        .map_err(|_| {
            BridgeError::new(ErrorCode::DeadlineExceeded, "App-server request timed out")
        })?;
        if result.is_ok() {
            self.healthy = true;
        }
        result
    }
    pub async fn initialize(&mut self) -> Result<ServerInfo, BridgeError> {
        if self.initialized {
            return Err(protocol());
        }
        let result=self.exchange("initialize",json!({"clientInfo":{"name":"osmosis_bridge","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true,"explicitGatewayOauth":true}})).await?;
        self.healthy = false;
        let info: ServerInfo = serde_json::from_value(result).map_err(|_| protocol())?;
        tokio::time::timeout(
            self.timeout,
            self.write(&json!({"method":"initialized","params":{}})),
        )
        .await
        .map_err(|_| BridgeError::new(ErrorCode::DeadlineExceeded, "Initialization timed out"))??;
        self.healthy = true;
        self.initialized = true;
        Ok(info)
    }
    /// Read terminal evidence for an exact recorded turn; never resume or execute.
    pub async fn local_terminal_turn(
        &mut self,
        thread_id: &str,
        turn_id: &str,
    ) -> Result<Option<bridge_store::tasks::Completion>, BridgeError> {
        self.ready()?;
        validate_id(thread_id)?;
        validate_id(turn_id)?;
        let mut cursor: Option<String> = None;
        for _ in 0..4 {
            let response=self.exchange("thread/turns/list",json!({"threadId":thread_id,"limit":100,"sortDirection":"desc","itemsView":"full","cursor":cursor})).await?;
            let data = response
                .get("data")
                .and_then(Value::as_array)
                .filter(|v| v.len() <= 100)
                .ok_or_else(protocol)?;
            if let Some(turn) = data
                .iter()
                .find(|turn| turn.get("id").and_then(Value::as_str) == Some(turn_id))
            {
                use bridge_store::tasks::Completion;
                return match turn.get("status").and_then(Value::as_str) {
                    Some("inProgress") => Ok(None),
                    Some("interrupted") => Ok(Some(Completion::Interrupted)),
                    Some("failed") => Ok(Some(Completion::Failed {
                        error: BridgeError::new(
                            ErrorCode::AdapterUnavailable,
                            "Native turn failed; raw error withheld",
                        ),
                    })),
                    Some("completed") => {
                        if turn
                            .get("itemsView")
                            .is_some_and(|v| v.as_str() != Some("full"))
                        {
                            return Err(protocol());
                        }
                        let items = turn
                            .get("items")
                            .and_then(Value::as_array)
                            .ok_or_else(protocol)?;
                        let mut finals = Vec::new();
                        let mut legacy = None;
                        for item in items.iter().filter(|item| {
                            item.get("type").and_then(Value::as_str) == Some("agentMessage")
                        }) {
                            let text = item
                                .get("text")
                                .and_then(Value::as_str)
                                .ok_or_else(protocol)?;
                            match item.get("phase").and_then(Value::as_str) {
                                Some("final_answer") => finals.push(text),
                                None => legacy = Some(text),
                                _ => (),
                            }
                        }
                        let summary = if finals.is_empty() {
                            legacy.unwrap_or_default().to_owned()
                        } else {
                            finals.join("\n\n")
                        };
                        if summary.len() > 512 * 1024 {
                            return Err(protocol());
                        }
                        Ok(Some(Completion::Succeeded {
                            summary,
                            artifacts: vec![],
                            changes: vec![],
                            changes_complete: false,
                        }))
                    }
                    _ => Err(protocol()),
                };
            }
            let next = response.get("nextCursor").filter(|v| !v.is_null());
            let Some(next) = next else {
                return Ok(None);
            };
            let next = next
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 4096)
                .ok_or_else(protocol)?;
            if cursor.as_deref() == Some(next) {
                return Err(protocol());
            }
            cursor = Some(next.into());
        }
        Ok(None)
    }
    pub(crate) fn into_review_io(self) -> Result<ReviewIo<R, W>, BridgeError> {
        self.ready()?;
        let mut bytes = Vec::new();
        for frame in self.backlog {
            serde_json::to_writer(&mut bytes, &frame).map_err(|_| protocol())?;
            bytes.push(b'\n');
        }
        Ok((std::io::Cursor::new(bytes).chain(self.reader), self.writer))
    }
    /// Local operator only: native permissions are retained, not certified for remote callers.
    pub async fn local_start_thread(
        &mut self,
        workspace: &WorkspaceRoot,
    ) -> Result<ThreadHeader, BridgeError> {
        self.ready()?;
        let response = self
            .exchange("thread/start", json!({"cwd":workspace.identity().path}))
            .await?;
        self.accept_local_thread(response, workspace, None)
    }
    /// Resume by exact mapped ID, never by history or rollout path. Refuse active threads.
    pub async fn local_resume_thread(
        &mut self,
        workspace: &WorkspaceRoot,
        id: &str,
    ) -> Result<ThreadHeader, BridgeError> {
        self.ready()?;
        validate_id(id)?;
        // A persisted paginated thread may reject thread/read until it is loaded.
        // These IDs come only from this operator's authorized bridge mapping.
        // Resume first, then validate native identity, cwd, policy and idle status.
        let response = self
            .exchange("thread/resume", json!({"threadId":id,"excludeTurns":true}))
            .await?;
        self.accept_local_thread(response, workspace, Some(id))
    }
    fn accept_local_thread(
        &mut self,
        response: Value,
        workspace: &WorkspaceRoot,
        expected: Option<&str>,
    ) -> Result<ThreadHeader, BridgeError> {
        self.healthy = false;
        let thread = response.get("thread").ok_or_else(protocol)?;
        validate_idle_thread(thread)?;
        let header: ThreadHeader =
            serde_json::from_value(thread.clone()).map_err(|_| protocol())?;
        validate_thread(&header, workspace)?;
        if expected.is_some_and(|id| id != header.id)
            || response.get("cwd").and_then(Value::as_str) != Some(&workspace.identity().path)
        {
            return Err(protocol());
        }
        // This is a local-native scope check, not the remote isolation assessment.
        if !matches!(
            response.pointer("/sandbox/type").and_then(Value::as_str),
            Some("readOnly" | "workspaceWrite" | "externalSandbox")
        ) {
            return Err(BridgeError::new(
                ErrorCode::PermissionDenied,
                "Native sandbox is unrestricted or unrecognized",
            ));
        }
        if !matches!(
            response.get("approvalsReviewer").and_then(Value::as_str),
            Some("user" | "auto_review" | "guardian_subagent")
        ) || response.get("approvalPolicy").is_none()
        {
            return Err(protocol());
        }
        self.local_thread = Some(header.id.clone());
        self.healthy = true;
        Ok(header)
    }
    /// Submit one prompt using native defaults. No model, tools, sandbox, approvals,
    /// system/developer instructions or configuration overrides are accepted.
    pub async fn local_start_turn(
        &mut self,
        id: &str,
        context: &bridge_protocol::ContextBundle,
    ) -> Result<String, BridgeError> {
        self.ready()?;
        context.validate()?;
        if self.local_thread.as_deref() != Some(id) {
            return Err(protocol());
        }
        let text = serde_json::to_string(context).map_err(|_| protocol())?;
        let response = self
            .exchange_mode(
                "turn/start",
                json!({"threadId":id,"input":[{"type":"text","text":text,"text_elements":[]}]}),
                true,
            )
            .await?;
        self.healthy = false;
        let turn = response
            .pointer("/turn/id")
            .and_then(Value::as_str)
            .ok_or_else(protocol)?;
        validate_id(turn)?;
        if !matches!(
            response.pointer("/turn/status").and_then(Value::as_str),
            Some("inProgress" | "completed" | "interrupted" | "failed")
        ) {
            return Err(protocol());
        }
        self.local_thread = None;
        self.healthy = true;
        Ok(turn.into())
    }
    fn ready(&self) -> Result<(), BridgeError> {
        if self.initialized && self.healthy {
            Ok(())
        } else {
            Err(disconnected())
        }
    }
    pub async fn list_threads(
        &mut self,
        workspace: &WorkspaceRoot,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<ThreadPage, BridgeError> {
        self.ready()?;
        if limit == 0 || limit > 100 || cursor.is_some_and(|c| c.len() > 4096) {
            return Err(BridgeError::invalid("Invalid discovery bounds"));
        }
        let result=self.exchange("thread/list",json!({"cwd":workspace.identity().path,"cursor":cursor,"limit":limit,"sourceKinds":["cli","vscode","exec","appServer"],"currentAccountOnly":true,"useStateDbOnly":true,"modelProviders":[],"archived":false})).await?;
        let page: ThreadPage = serde_json::from_value(result).map_err(|_| protocol())?;
        if page.data.len() > limit as usize
            || page.next_cursor.as_ref().is_some_and(|c| c.len() > 4096)
        {
            return Err(protocol());
        }
        for thread in &page.data {
            validate_thread(thread, workspace)?;
        }
        Ok(page)
    }
    pub async fn thread_metadata(
        &mut self,
        workspace: &WorkspaceRoot,
        id: &str,
    ) -> Result<ThreadHeader, BridgeError> {
        self.ready()?;
        validate_id(id)?;
        let result = self
            .exchange("thread/read", json!({"threadId":id,"includeTurns":false}))
            .await?;
        let thread: ThreadHeader =
            serde_json::from_value(result.get("thread").ok_or_else(protocol)?.clone())
                .map_err(|_| protocol())?;
        validate_thread(&thread, workspace)?;
        if thread.id != id {
            return Err(protocol());
        }
        Ok(thread)
    }
    pub async fn policy_assessment(
        &mut self,
        workspace: &WorkspaceRoot,
    ) -> Result<super::policy::PolicyAssessment, BridgeError> {
        self.ready()?;
        let result = self
            .exchange(
                "config/read",
                json!({"cwd":workspace.identity().path,"includeLayers":false}),
            )
            .await?;
        let config = result
            .get("config")
            .filter(|v| v.is_object())
            .ok_or_else(protocol)?;
        Ok(super::policy::assess_config(config))
    }
}
fn validate_idle_thread(thread: &Value) -> Result<(), BridgeError> {
    if !matches!(
        thread.pointer("/status/type").and_then(Value::as_str),
        Some("idle" | "notLoaded")
    ) {
        return Err(BridgeError::new(
            ErrorCode::SessionBusy,
            "Native thread is active or its status is unknown",
        ));
    }
    Ok(())
}
fn validate_id(id: &str) -> Result<(), BridgeError> {
    if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
        Err(protocol())
    } else {
        Ok(())
    }
}
fn validate_thread(thread: &ThreadHeader, workspace: &WorkspaceRoot) -> Result<(), BridgeError> {
    validate_id(&thread.id)?;
    if thread.cwd != workspace.identity().path {
        return Err(BridgeError::new(
            ErrorCode::PermissionDenied,
            "Native thread is outside the authorized workspace",
        ));
    }
    Ok(())
}
pub struct NativeProcess {
    pub client: ReadOnlyClient<ChildStdout, ChildStdin>,
    child: Child,
}
impl NativeProcess {
    pub async fn spawn(executable: &Path, workspace: &WorkspaceRoot) -> Result<Self, BridgeError> {
        if super::probe_version(executable).await? != SUPPORTED_VERSION {
            return Err(BridgeError::new(
                ErrorCode::IncompatibleProtocol,
                "Codex version is outside the tested protocol contract",
            ));
        }
        let mut child = Command::new(executable)
            .args(["app-server", "--listen", "stdio://"])
            .current_dir(&workspace.identity().path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| disconnected())?;
        let input = child.stdin.take().ok_or_else(disconnected)?;
        let output = child.stdout.take().ok_or_else(disconnected)?;
        Ok(Self {
            client: ReadOnlyClient::new(output, input, Duration::from_secs(15)),
            child,
        })
    }
    /// Drive only a turn already acknowledged by this connection's trusted runtime.
    /// Does not create, resume or dispatch a turn, or bypass the execution gate.
    pub async fn drive_acknowledged_turn(
        self,
        store: &bridge_store::Store,
        dispatch: &bridge_store::tasks::Dispatch,
        limits: super::worker::WorkerLimits,
    ) -> Result<(), BridgeError> {
        let Self { client, mut child } = self;
        let result = super::worker::drive(client, store, dispatch, limits).await;
        // Closing the app-server is not evidence that a native turn was interrupted.
        // The driver records unknown outcomes before returning on lost transport.
        let _ = child.kill().await;
        let _ = child.wait().await;
        result
    }
    pub async fn close(mut self) -> Result<(), BridgeError> {
        self.child.kill().await.map_err(|_| disconnected())?;
        self.child.wait().await.map_err(|_| disconnected())?;
        Ok(())
    }
}
