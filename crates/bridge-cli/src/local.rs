//! Operator-only native execution. This is not an authenticated remote ingress.
use bridge_adapter_codex::{client::NativeProcess, worker::WorkerLimits};
use bridge_core::workspace::WorkspaceRoot;
use bridge_protocol::{requests::*, *};
use bridge_store::{Store, setup::MailboxSetup, tasks::TaskLimits};
use clap::Subcommand;
use serde::Deserialize;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Subcommand)]
pub enum LocalCommand {
    /// Provision one local agent and explicitly grant workspace read/execute access.
    Init {
        #[arg(long)]
        config: PathBuf,
        /// Add a new local agent to an existing owner/workspace with a matching root.
        #[arg(long)]
        existing_workspace: bool,
    },
    /// Create a native session and execute its first delegate request on one connection.
    Start {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        request: PathBuf,
    },
    /// Enqueue a typed delegate/resume JSON request; returns before execution.
    Submit {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        request: PathBuf,
    },
    /// Execute exactly this queued task while holding exclusive runtime ownership.
    Run {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        task: String,
    },
    /// Inspect a persistent task and its result without launching Codex.
    Inspect {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        task: String,
    },
    /// Reconcile a known native turn from persisted terminal history; never replay it.
    Reconcile {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        task: String,
    },
    /// Persist cancellation intent; the owning worker sends native interruption.
    Cancel {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        task: String,
    },
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ExecutionScope {
    LocalOperatorNativePermissions,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    state: PathBuf,
    workspace_root: PathBuf,
    codex: PathBuf,
    agent: MailboxSetup,
    execution_scope: ExecutionScope,
    #[serde(default)]
    worker: WorkerLimits,
    #[serde(default)]
    publication: crate::updates::PublicationConfig,
}
fn now() -> Result<i64, &'static str> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .ok_or("Clock unavailable")
}
fn id<T: serde::de::DeserializeOwned>(value: String) -> Result<T, &'static str> {
    serde_json::from_value(serde_json::Value::String(value)).map_err(|_| "Invalid identifier")
}
fn output(value: &impl serde::Serialize) -> Result<(), &'static str> {
    println!(
        "{}",
        serde_json::to_string(value).map_err(|_| "Cannot encode receipt")?
    );
    std::io::stdout()
        .flush()
        .map_err(|_| "Cannot write receipt")
}
fn request_file(path: &Path) -> Result<TaskSubmission, &'static str> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(
            rustix::fs::OFlags::NONBLOCK.bits() as i32 | rustix::fs::OFlags::NOFOLLOW.bits() as i32,
        )
        .open(path)
        .map_err(|_| "Cannot open task request")?;
    if !file
        .metadata()
        .map_err(|_| "Cannot inspect task request")?
        .is_file()
    {
        return Err("Task request must be a regular file");
    }
    let mut bytes = Vec::new();
    file.take(300 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read task request")?;
    if bytes.len() > 300 * 1024 {
        return Err("Task request exceeds size limit");
    }
    let request: TaskSubmission =
        serde_json::from_slice(&bytes).map_err(|_| "Invalid task request")?;
    request.validate().map_err(|_| "Invalid task request")?;
    Ok(request)
}
async fn validate_session(
    store: &Store,
    config: &Config,
    root: &WorkspaceRoot,
    session: SessionId,
) -> Result<(), &'static str> {
    store
        .validate_local_session(
            config.agent.owner,
            session,
            config.agent.services[0].id,
            config.agent.workspace_id,
            root,
        )
        .await
        .map_err(|_| "Session is outside the configured service/workspace or its grant was revoked")
}
pub async fn run(command: LocalCommand) -> Result<(), &'static str> {
    let publication_path = match &command {
        LocalCommand::Start { config, .. }
        | LocalCommand::Run { config, .. }
        | LocalCommand::Reconcile { config, .. }
        | LocalCommand::Cancel { config, .. } => Some(config.clone()),
        _ => None,
    };
    let result = run_command(command).await;
    // Even an unsuccessful native invocation can have persisted a terminal result
    // (for example queued expiry). Publication never replaces its execution result.
    if let Some(path) = publication_path {
        let publication = async {
            let config: Config = crate::mailbox::json_file(&path)?;
            let state = crate::mailbox::resolve(
                path.parent().unwrap_or_else(|| Path::new(".")),
                config.state,
            );
            if !state.is_file() {
                return Ok(());
            }
            let Some(service) = config.agent.services.first() else {
                return Ok(());
            };
            let store = Store::open(&state)
                .await
                .map_err(|_| "Cannot open project update state")?;
            crate::updates::publish_batch(
                &store,
                config.agent.owner,
                config.agent.workspace_id,
                service.id,
                config.publication,
            )
            .await?;
            store.close().await;
            Ok::<(), &'static str>(())
        }
        .await;
        if let Err(error) = publication {
            eprintln!(
                "{}",
                serde_json::json!({"project_publication_error": error})
            );
        }
    }
    result
}
async fn run_command(command: LocalCommand) -> Result<(), &'static str> {
    let config_path = match &command {
        LocalCommand::Init { config, .. }
        | LocalCommand::Start { config, .. }
        | LocalCommand::Submit { config, .. }
        | LocalCommand::Run { config, .. }
        | LocalCommand::Inspect { config, .. }
        | LocalCommand::Cancel { config, .. }
        | LocalCommand::Reconcile { config, .. } => config,
    };
    let mut config: Config = crate::mailbox::json_file(config_path)?;
    config.publication.validate()?;
    config
        .worker
        .validate()
        .map_err(|_| "Invalid worker limits")?;
    config
        .agent
        .validate()
        .map_err(|_| "Invalid local agent setup")?;
    if config.agent.services.len() != 1 {
        return Err("Local configuration requires exactly one agent");
    }
    match config.execution_scope {
        ExecutionScope::LocalOperatorNativePermissions => (),
    }
    let base = config_path.parent().unwrap_or_else(|| Path::new("."));
    config.state = crate::mailbox::resolve(base, config.state);
    config.workspace_root = crate::mailbox::resolve(base, config.workspace_root);
    // A bare executable name uses PATH; a configured relative path is relative to config.
    if config.codex.components().count() > 1 {
        config.codex = crate::mailbox::resolve(base, config.codex);
    }
    if matches!(
        command,
        LocalCommand::Init {
            existing_workspace: false,
            ..
        }
    ) {
        let parent = config.state.parent().ok_or("State directory required")?;
        if !parent.exists() {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)
                .map_err(|_| "Cannot create private state directory")?;
        }
    } else if !config.state.is_file() {
        return Err("Existing private state database required");
    }
    let store = Store::open(&config.state)
        .await
        .map_err(|_| "Cannot open private state")?;
    let owner = config.agent.owner;
    // Cancellation and inspection remain available after revoking execution or deleting a workspace.
    match &command {
        LocalCommand::Inspect { task, .. } | LocalCommand::Cancel { task, .. } => {
            let task_id: TaskId = id(task.clone())?;
            let task = store
                .task(owner, task_id)
                .await
                .map_err(|_| "Cannot inspect task")?
                .ok_or("Task is unavailable")?;
            if task.service_id != config.agent.services[0].id {
                return Err("Task is outside the configured agent");
            }
            if matches!(command, LocalCommand::Cancel { .. }) {
                return output(
                    &store
                        .request_cancellation(owner, task_id, now()?)
                        .await
                        .map_err(|_| "Cannot cancel task")?,
                );
            }
            return output(
                &serde_json::json!({"receipt":task.receipt,"native_turn_id":task.native_turn_id,"result":task.result,"deadline_ms":task.deadline_ms}),
            );
        }
        _ => (),
    }
    let root = WorkspaceRoot::open(&config.workspace_root).map_err(|_| "Cannot open workspace")?;
    if matches!(command, LocalCommand::Init { .. }) {
        let _guard = store
            .lock_runtime()
            .map_err(|_| "Another runtime owns this state")?;
        if matches!(
            command,
            LocalCommand::Init {
                existing_workspace: true,
                ..
            }
        ) {
            store
                .initialize_local_agent_in_workspace(&config.agent, &root, now()?)
                .await
        } else {
            store
                .initialize_local_agent(&config.agent, &root, now()?)
                .await
        }
        .map_err(|_| "Local setup conflicts with existing state or workspace identity")?;
        return output(
            &serde_json::json!({"owner":owner,"workspace_id":config.agent.workspace_id,"agent_id":config.agent.services[0].id,"execution_scope":"local_operator_native_permissions","remote_execution":false}),
        );
    }
    store
        .validate_local_workspace(
            owner,
            config.agent.services[0].id,
            config.agent.workspace_id,
            &root,
        )
        .await
        .map_err(|_| "Workspace identity or execution grants do not match configuration")?;
    if let LocalCommand::Submit { request, .. } = command {
        let request = request_file(&request)?;
        validate_session(&store, &config, &root, request.session_id()).await?;
        return output(
            &store
                .enqueue_authorized(owner, &request, now()?, TaskLimits::default())
                .await
                .map_err(|_| "Task submission rejected; check lineage, grants and retry key")?,
        );
    }
    let _guard = store
        .lock_runtime()
        .map_err(|_| "Another local runtime owns this state database")?;
    store
        .recover_inflight(now()?)
        .await
        .map_err(|_| "Cannot reconcile interrupted runtime state")?;
    if let LocalCommand::Reconcile { task, .. } = command {
        let task_id: TaskId = id(task)?;
        let task = store
            .task(owner, task_id)
            .await
            .map_err(|_| "Cannot read uncertain task")?
            .ok_or("Task unavailable")?;
        validate_session(&store, &config, &root, task.receipt.session_id).await?;
        if !matches!(
            task.receipt.state,
            TaskState::Reconciling | TaskState::OutcomeUnknown
        ) {
            return Err("Task does not require reconciliation");
        }
        let turn = task
            .native_turn_id
            .as_deref()
            .ok_or("No acknowledged native turn; cannot infer or replay an uncertain submission")?;
        let native = store
            .native_session(owner, task.receipt.session_id)
            .await
            .map_err(|_| "Cannot read session mapping")?
            .ok_or("Native session unavailable")?;
        let mut process = NativeProcess::spawn(&config.codex, &root)
            .await
            .map_err(|_| "Cannot start supported Codex")?;
        let result = async {
            process
                .client
                .initialize()
                .await
                .map_err(|_| "Native initialization failed")?;
            let completion = process
                .client
                .local_terminal_turn(&native, turn)
                .await
                .map_err(|_| "Cannot read bounded native terminal evidence")?
                .ok_or("Native turn has no terminal evidence in the bounded history window")?;
            store
                .reconcile_terminal(owner, task_id, turn, completion, now()?)
                .await
                .map_err(|_| "Cannot persist reconciled evidence")?;
            let result = store
                .task(owner, task_id)
                .await
                .map_err(|_| "Cannot read reconciled task")?
                .ok_or("Task unavailable")?;
            output(&serde_json::json!({"receipt":result.receipt,"result":result.result}))
        }
        .await;
        let _ = process.close().await;
        return result;
    }
    let (first, selected) = match command {
        LocalCommand::Start { request, .. } => {
            let request = request_file(&request)?;
            if !matches!(request, TaskSubmission::Delegate(_)) {
                return Err("Start requires a delegate request with a new bridge session ID");
            }
            if store
                .native_session(owner, request.session_id())
                .await
                .map_err(|_| "Cannot check session mapping")?
                .is_some()
            {
                validate_session(&store, &config, &root, request.session_id()).await?;
                // Retry returns the existing receipt, never creates or executes another turn.
                return output(
                    &store
                        .replay_submission(owner, &request, now()?)
                        .await
                        .map_err(|_| "Start retry conflicts with existing session/task")?,
                );
            }
            (Some(request), None)
        }
        LocalCommand::Run { task, .. } => (None, Some(id::<TaskId>(task)?)),
        _ => return Err("Unsupported local operation"),
    };
    let existing = if let Some(task_id) = selected {
        let task = store
            .task(owner, task_id)
            .await
            .map_err(|_| "Cannot inspect task")?
            .ok_or("Task is unavailable")?;
        validate_session(&store, &config, &root, task.receipt.session_id).await?;
        if task.receipt.state != TaskState::Queued {
            return Err("Task is not queued; completed or uncertain work is never replayed");
        }
        Some(task)
    } else {
        None
    };
    let mut process = NativeProcess::spawn(&config.codex, &root)
        .await
        .map_err(|_| "Cannot start supported Codex app-server")?;
    let prepare=async {
        process.client.initialize().await.map_err(|_|"Native initialization failed")?;
        let (task_id,native)=if let Some(request)=first {
            let header=process.client.local_start_thread(&root).await.map_err(|_|"Native session creation or permission validation failed")?;
            let session=Session{id:request.session_id(),service_id:config.agent.services[0].id,workspace_id:config.agent.workspace_id,active_task:None};
            store.map_session(owner,&session,&header.id).await.map_err(|_|"Native session created but mapping failed; do not infer retry identity")?;
            let receipt=store.enqueue_authorized(owner,&request,now()?,TaskLimits::default()).await.map_err(|_|"Cannot persist first task")?;
            output(&serde_json::json!({"session":session,"native_session_id":header.id,"receipt":receipt}))?;
            (receipt.task_id,header.id)
        } else {
            let task=existing.as_ref().ok_or("Task is unavailable")?;
            let native=store.native_session(owner,task.receipt.session_id).await.map_err(|_|"Cannot read session mapping")?.ok_or("Session mapping unavailable")?;
            process.client.local_resume_thread(&root,&native).await.map_err(|_|"Native session is busy, unavailable, or has unsupported permissions")?;
            (task.receipt.task_id,native)
        };
        let dispatch=store.claim_task(owner,task_id,now()?,TaskLimits::default()).await.map_err(|_|"Cannot claim task")?.ok_or("Task expired, was cancelled, or runtime capacity is reserved")?;
        Ok::<_,&'static str>((dispatch,native))
    }.await;
    let (dispatch, native) = match prepare {
        Ok(v) => v,
        Err(e) => {
            let _ = process.close().await;
            return Err(e);
        }
    };
    let task_id = dispatch.task.receipt.task_id;
    output(&dispatch.task.receipt)?;
    let context = match &dispatch.task.submission {
        TaskSubmission::Delegate(r) => &r.context,
        TaskSubmission::Resume(r) => &r.context,
    };
    let start = async {
        let current = store
            .task(owner, task_id)
            .await
            .map_err(|_| "Cannot recheck task")?
            .ok_or("Task unavailable")?;
        let remaining = current.deadline_ms - now()?;
        if remaining <= 0 || current.cancellation.is_some() {
            return Err("Task was cancelled or expired before native submission");
        }
        let turn = tokio::time::timeout(
            std::time::Duration::from_millis(remaining as u64),
            process.client.local_start_turn(&native, context),
        )
        .await
        .map_err(|_| "Native submission timed out; outcome requires reconciliation")?
        .map_err(|_| "Native submission failed; outcome requires reconciliation")?;
        store
            .acknowledge_dispatch(owner, task_id, &dispatch.token, &turn, now()?)
            .await
            .map_err(|_| "Native turn accepted but durable acknowledgement failed")?;
        Ok::<(), &'static str>(())
    }
    .await;
    if let Err(e) = start {
        let recorded = store
            .mark_outcome_unknown(owner, task_id, &dispatch.token, now()?)
            .await;
        let _ = process.close().await;
        recorded
            .map_err(|_| "Native outcome is uncertain and persistence failed; recovery required")?;
        return Err(e);
    }
    if let Err(error) = process
        .drive_acknowledged_turn(&store, &dispatch, config.worker)
        .await
    {
        // Bridge errors contain bounded, redacted diagnostic text, never native payloads.
        eprintln!("{}", serde_json::json!({"native_error":error}));
        match store
            .mark_outcome_unknown(owner, task_id, &dispatch.token, now()?)
            .await
        {
            Ok(()) => (),
            Err(bridge_store::StoreError::Task(e)) if e.code == ErrorCode::StaleDispatch => (),
            Err(_) => return Err("Native outcome persistence failed; recovery required"),
        }
        return Err("Native stream ended without a confirmed result; inspect task state");
    }
    let task = store
        .task(owner, task_id)
        .await
        .map_err(|_| "Cannot read completed task")?
        .ok_or("Completed task is unavailable")?;
    output(&serde_json::json!({"receipt":task.receipt,"result":task.result}))
}
