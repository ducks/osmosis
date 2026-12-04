//! Read-only app-server client pinned to the installed, schema-checked CLI.
//! There is deliberately no raw public RPC or turn-start method.
use bridge_core::workspace::WorkspaceRoot;
use bridge_protocol::{BridgeError, ErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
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

pub struct ReadOnlyClient<R, W> {
    reader: BufReader<R>,
    writer: W,
    next_id: u64,
    timeout: Duration,
    healthy: bool,
    initialized: bool,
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
    pub(crate) fn into_review_io(self) -> Result<(BufReader<R>, W), BridgeError> {
        self.ready()?;
        Ok((self.reader, self.writer))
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
