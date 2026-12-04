//! Bounded native event/review driver for an already acknowledged turn.
//! Task dispatch and effective-policy validation are prerequisites, not supplied here.
use crate::{
    approvals,
    client::{MAX_FRAME_BYTES, ReadOnlyClient},
};
use bridge_protocol::{approvals::ReviewPrompt, *};
use bridge_store::{
    Store, StoreError,
    approvals::ReviewConnection,
    tasks::{Completion, Dispatch},
};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio_util::codec::{FramedRead, LinesCodec};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerLimits {
    pub poll_ms: u64,
    pub write_timeout_ms: u64,
    pub interrupt_grace_ms: u64,
    pub max_events: usize,
}
impl Default for WorkerLimits {
    fn default() -> Self {
        Self {
            poll_ms: 100,
            write_timeout_ms: 5000,
            interrupt_grace_ms: 5000,
            max_events: 10_000,
        }
    }
}
impl WorkerLimits {
    pub fn validate(self) -> Result<(), BridgeError> {
        if !(10..=5000).contains(&self.poll_ms)
            || !(10..=30_000).contains(&self.write_timeout_ms)
            || !(10..=30_000).contains(&self.interrupt_grace_ms)
            || !(1..=100_000).contains(&self.max_events)
        {
            return Err(BridgeError::invalid("Invalid worker limits"));
        }
        Ok(())
    }
}
fn error(code: ErrorCode, text: &str) -> BridgeError {
    BridgeError::new(code, text)
}
fn protocol() -> BridgeError {
    error(
        ErrorCode::IncompatibleProtocol,
        "Unexpected native turn event",
    )
}
fn storage(e: StoreError) -> BridgeError {
    match e {
        StoreError::Task(e) => e,
        StoreError::Denied => error(ErrorCode::PermissionDenied, "Task authority is unavailable"),
        _ => error(ErrorCode::AdapterUnavailable, "Task persistence failed"),
    }
}
fn now() -> Result<i64, BridgeError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .ok_or_else(protocol)
}
async fn write<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: Value,
    limits: WorkerLimits,
) -> Result<(), BridgeError> {
    let mut bytes = serde_json::to_vec(&frame).map_err(|_| protocol())?;
    if bytes.len() >= MAX_FRAME_BYTES {
        return Err(protocol());
    }
    bytes.push(b'\n');
    tokio::time::timeout(Duration::from_millis(limits.write_timeout_ms), async {
        writer.write_all(&bytes).await?;
        writer.flush().await
    })
    .await
    .map_err(|_| {
        error(
            ErrorCode::DeadlineExceeded,
            "Native response write timed out",
        )
    })?
    .map_err(|_| {
        error(
            ErrorCode::AdapterUnavailable,
            "Native response delivery is uncertain",
        )
    })
}
fn valid_patch(item: &Value) -> bool {
    item.get("type").and_then(Value::as_str) == Some("fileChange")
        && item
            .get("changes")
            .and_then(Value::as_array)
            .is_some_and(|changes| {
                !changes.is_empty()
                    && changes.iter().all(|change| {
                        change
                            .get("path")
                            .and_then(Value::as_str)
                            .is_some_and(|p| !p.is_empty())
                            && change.get("diff").is_some_and(Value::is_string)
                            && matches!(
                                change.pointer("/kind/type").and_then(Value::as_str),
                                Some("add" | "delete" | "update")
                            )
                    })
            })
}
struct Pending {
    id: ApprovalId,
    prompt: ReviewPrompt,
    consumed: bool,
}
struct Driver<'a> {
    store: &'a Store,
    connection: ReviewConnection,
    thread: String,
    turn: String,
    pending: BTreeMap<String, Pending>,
    seen: BTreeSet<String>,
    items: BTreeMap<String, Value>,
    item_bytes: usize,
    final_messages: Vec<String>,
    message_ids: BTreeSet<String>,
    last_unclassified_message: Option<String>,
    message_bytes: usize,
    interrupt_id: String,
    interrupt_deadline: Option<tokio::time::Instant>,
    limits: WorkerLimits,
}
impl Driver<'_> {
    fn identity(&self, params: &Value, require_turn: bool) -> Result<(), BridgeError> {
        if params.get("threadId").and_then(Value::as_str) != Some(self.thread.as_str())
            || (require_turn
                && params.get("turnId").and_then(Value::as_str) != Some(self.turn.as_str()))
        {
            return Err(error(
                ErrorCode::IncompatibleProtocol,
                "Native task event identity does not match the active turn",
            ));
        }
        Ok(())
    }
    async fn interrupt<W: AsyncWrite + Unpin>(
        &mut self,
        writer: &mut W,
    ) -> Result<(), BridgeError> {
        if self.interrupt_deadline.is_none() {
            self.interrupt_deadline = Some(
                tokio::time::Instant::now() + Duration::from_millis(self.limits.interrupt_grace_ms),
            );
            write(writer,json!({"id":self.interrupt_id,"method":"turn/interrupt","params":{"threadId":self.thread,"turnId":self.turn}}),self.limits).await?;
        }
        Ok(())
    }
    async fn poll<W: AsyncWrite + Unpin>(&mut self, writer: &mut W) -> Result<(), BridgeError> {
        let at = now()?;
        let task = self
            .store
            .current_review_task(&self.connection)
            .await
            .map_err(storage)?;
        if task.native_turn_id.as_deref() != Some(&self.turn)
            || !matches!(
                task.receipt.state,
                TaskState::Running | TaskState::WaitingForApproval
            )
        {
            return Err(error(
                ErrorCode::StaleDispatch,
                "Task is no longer owned by this worker",
            ));
        }
        if at >= task.deadline_ms {
            self.store.expire_tasks(at).await.map_err(storage)?;
        }
        if task.cancellation.is_some() || at >= task.deadline_ms {
            return self.interrupt(writer).await;
        }
        if self.interrupt_deadline.is_some() {
            return Ok(());
        }
        for request in self.pending.values_mut().filter(|p| !p.consumed) {
            let response = match self
                .store
                .take_review_response(&self.connection, request.id, at)
                .await
            {
                Ok(response) => response,
                // Revocation/recovery/cancellation may race the task read above.
                Err(StoreError::Denied | StoreError::Task(_)) => {
                    return self.interrupt(writer).await;
                }
                Err(e) => return Err(storage(e)),
            };
            if let Some(response) = response {
                request.consumed = true;
                let frame = approvals::review_response(&request.prompt, &response)?;
                write(writer, frame, self.limits).await?;
            }
        }
        Ok(())
    }
    async fn frame<W: AsyncWrite + Unpin>(
        &mut self,
        writer: &mut W,
        frame: Value,
    ) -> Result<bool, BridgeError> {
        let object = frame.as_object().ok_or_else(protocol)?;
        let Some(method) = object.get("method") else {
            if self.interrupt_deadline.is_none()
                || object.get("id") != Some(&json!(self.interrupt_id))
                || object.contains_key("result") == object.contains_key("error")
            {
                return Err(protocol());
            }
            if object.contains_key("error") {
                return Err(error(
                    ErrorCode::OutcomeUnknown,
                    "Native interruption failed",
                ));
            }
            return Ok(false); // RPC acknowledgement is not terminal evidence.
        };
        let method = method.as_str().ok_or_else(protocol)?;
        if object.contains_key("result") || object.contains_key("error") {
            return Err(protocol());
        }
        let params = object.get("params").ok_or_else(protocol)?;
        if let Some(id) = object.get("id") {
            if !(id.is_string() || id.is_i64() || id.is_u64()) {
                return Err(protocol());
            }
            if self.interrupt_deadline.is_some() {
                write(
                    writer,
                    approvals::deny_unhandled(method, id.clone()),
                    self.limits,
                )
                .await?;
                return Ok(false);
            }
            let mut prompt = match approvals::review(method, id, params) {
                Ok(p) => p,
                Err(_) => {
                    write(
                        writer,
                        approvals::deny_unhandled(method, id.clone()),
                        self.limits,
                    )
                    .await?;
                    self.interrupt(writer).await?;
                    return Ok(false);
                }
            };
            self.identity(params, true)?;
            // File approval requests may omit the proposed diff; require the native
            // item evidence, never an agent-written description, before offering accept.
            if method == "item/fileChange/requestApproval" {
                let Some(item) = self
                    .items
                    .get(&prompt.native_item)
                    .filter(|v| valid_patch(v))
                else {
                    write(
                        writer,
                        approvals::deny_unhandled(method, id.clone()),
                        self.limits,
                    )
                    .await?;
                    self.interrupt(writer).await?;
                    return Ok(false);
                };
                prompt.preview =
                    serde_json::to_string_pretty(&json!({"request":params,"nativeItem":item}))
                        .map_err(|_| protocol())?;
                prompt.validate()?;
            }
            if self.seen.contains(&prompt.request_key)
                && !self.pending.contains_key(&prompt.request_key)
            {
                return Err(protocol());
            }
            let review = self
                .store
                .enqueue_review(&self.connection, &prompt, now()?)
                .await
                .map_err(storage)?;
            if let Some(existing) = self.pending.get(&prompt.request_key) {
                if existing.prompt != prompt {
                    return Err(protocol());
                }
            } else {
                self.seen.insert(prompt.request_key.clone());
                self.pending.insert(
                    prompt.request_key.clone(),
                    Pending {
                        id: review,
                        prompt,
                        consumed: false,
                    },
                );
            }
            return Ok(false);
        }
        match method {
            "serverRequest/resolved" => {
                self.identity(params, false)?;
                let id = params
                    .get("requestId")
                    .filter(|v| v.is_string() || v.is_i64() || v.is_u64())
                    .ok_or_else(protocol)?;
                let key = serde_json::to_string(id).map_err(|_| protocol())?;
                if self.pending.remove(&key).is_some() && self.interrupt_deadline.is_none() {
                    self.store
                        .resolve_review(&self.connection, &key, now()?)
                        .await
                        .map_err(storage)?;
                }
            }
            "item/started" | "item/completed" => {
                self.identity(params, true)?;
                let item = params.get("item").ok_or_else(protocol)?;
                let id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && s.len() <= 256)
                    .ok_or_else(protocol)?;
                let kind = item
                    .get("type")
                    .and_then(Value::as_str)
                    .ok_or_else(protocol)?;
                if method == "item/started" && kind == "fileChange" {
                    let bytes = serde_json::to_vec(item).map_err(|_| protocol())?.len();
                    self.item_bytes = self.item_bytes.checked_add(bytes).ok_or_else(protocol)?;
                    if self.item_bytes > MAX_FRAME_BYTES || self.items.contains_key(id) {
                        return Err(protocol());
                    }
                    self.items.insert(id.into(), item.clone());
                }
                if method == "item/completed" {
                    if let Some(previous) = self.items.remove(id) {
                        self.item_bytes -=
                            serde_json::to_vec(&previous).map_err(|_| protocol())?.len();
                    }
                    if kind == "agentMessage" {
                        let text = item
                            .get("text")
                            .and_then(Value::as_str)
                            .ok_or_else(protocol)?;
                        self.message_bytes += text.len();
                        if self.message_bytes > 512 * 1024 || !self.message_ids.insert(id.into()) {
                            return Err(protocol());
                        }
                        match item.get("phase").and_then(Value::as_str) {
                            Some("final_answer") => self.final_messages.push(text.into()),
                            None => self.last_unclassified_message = Some(text.into()),
                            _ => (),
                        }
                    }
                }
            }
            "turn/completed" => {
                self.identity(params, false)?;
                let turn = params.get("turn").ok_or_else(protocol)?;
                if turn.get("id").and_then(Value::as_str) != Some(&self.turn) {
                    return Err(protocol());
                }
                let completion = match turn.get("status").and_then(Value::as_str) {
                    Some("completed") => Completion::Succeeded {
                        summary: if self.final_messages.is_empty() {
                            self.last_unclassified_message.clone().unwrap_or_default()
                        } else {
                            self.final_messages.join("\n\n")
                        },
                        artifacts: vec![],
                        changes: vec![],
                        changes_complete: false,
                    },
                    Some("interrupted") => Completion::Interrupted,
                    Some("failed") => Completion::Failed {
                        error: error(
                            ErrorCode::AdapterUnavailable,
                            "Native turn failed; raw error withheld",
                        ),
                    },
                    _ => return Err(protocol()),
                };
                self.store
                    .complete_review_turn(&self.connection, &self.turn, completion, now()?)
                    .await
                    .map_err(storage)?;
                return Ok(true);
            }
            _ => {
                // Non-task notifications (including token usage for a prior turn
                // after resume) carry no completion/approval authority. Ignore them;
                // the stream's frame, time and event limits still apply.
            }
        }
        Ok(false)
    }
}

/// Own the stream until terminal evidence or an unknown outcome. Caller must keep
/// this future alive; on process death exclusive startup recovery fences the task.
/// No task submission, policy override, raw RPC, or automatic approval is exposed.
pub async fn drive<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    client: ReadOnlyClient<R, W>,
    store: &Store,
    dispatch: &Dispatch,
    limits: WorkerLimits,
) -> Result<(), BridgeError> {
    limits.validate()?;
    let (reader, mut writer) = client.into_review_io()?;
    let task = store
        .task(dispatch.task.owner, dispatch.task.receipt.task_id)
        .await
        .map_err(storage)?
        .ok_or_else(|| error(ErrorCode::PermissionDenied, "Task is unavailable"))?;
    let turn = task.native_turn_id.clone().ok_or_else(protocol)?;
    let thread = store
        .native_session(task.owner, task.receipt.session_id)
        .await
        .map_err(storage)?
        .ok_or_else(protocol)?;
    let connection = store
        .open_review_connection(task.owner, task.receipt.task_id, &dispatch.token, now()?)
        .await
        .map_err(storage)?;
    let mut driver = Driver {
        store,
        connection,
        thread,
        turn,
        pending: BTreeMap::new(),
        seen: BTreeSet::new(),
        items: BTreeMap::new(),
        item_bytes: 0,
        final_messages: Vec::new(),
        message_ids: BTreeSet::new(),
        last_unclassified_message: None,
        message_bytes: 0,
        interrupt_id: format!("osmosis-interrupt-{}", task.receipt.task_id),
        interrupt_deadline: None,
        limits,
    };
    let result = run_stream(&mut driver, reader, &mut writer).await;
    if result.is_err() {
        match store
            .lose_review_connection(&driver.connection, now()?)
            .await
        {
            Ok(()) => (),
            Err(StoreError::Task(e)) if e.code == ErrorCode::StaleDispatch => (),
            Err(e) => return Err(storage(e)),
        }
    }
    result
}
async fn run_stream<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    driver: &mut Driver<'_>,
    reader: R,
    writer: &mut W,
) -> Result<(), BridgeError> {
    let limits = driver.limits;
    let mut frames = FramedRead::new(reader, LinesCodec::new_with_max_length(MAX_FRAME_BYTES));
    let mut ticker = tokio::time::interval(Duration::from_millis(limits.poll_ms));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut events = 0;
    loop {
        if driver
            .interrupt_deadline
            .is_some_and(|deadline| tokio::time::Instant::now() >= deadline)
        {
            return Err(error(
                ErrorCode::OutcomeUnknown,
                "Native interruption was not confirmed",
            ));
        }
        // FramedRead retains partial input across polls; selecting the timer never
        // discards bytes from an incomplete JSONL frame. Timer first prevents floods
        // from starving deadline/cancellation checks.
        tokio::select! {
            biased;
            _=ticker.tick()=>driver.poll(writer).await?,
            frame=frames.next()=>{
                let frame=frame.ok_or_else(||error(ErrorCode::OutcomeUnknown,"Native connection closed before terminal evidence"))?.map_err(|_|protocol())?;
                events+=1;
                if events>limits.max_events {return Err(error(ErrorCode::DeadlineExceeded,"Native event limit exceeded"));}
                if driver.frame(writer,serde_json::from_str(&frame).map_err(|_|protocol())?).await? {return Ok(());}
            }
        }
    }
}
