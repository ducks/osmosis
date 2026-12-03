//! Local operator review. A terminal is a guard against accidental automation,
//! not human attestation; same-UID host processes remain in the trust boundary.
use bridge_protocol::{ApprovalId, PrincipalId, TaskId, approvals::*};
use bridge_store::Store;
use clap::Subcommand;
use std::{
    collections::BTreeMap,
    io::{self, IsTerminal, Write},
    path::PathBuf,
};

#[derive(Subcommand)]
pub enum ReviewCommand {
    /// Inspect requests for one task, including effective invalidation status.
    List {
        #[arg(long)]
        state: PathBuf,
        #[arg(long)]
        principal: String,
        #[arg(long)]
        task: String,
    },
    /// Review the full native payload and select offered choices interactively.
    Respond {
        #[arg(long)]
        state: PathBuf,
        #[arg(long)]
        principal: String,
        #[arg(long)]
        task: String,
        #[arg(long)]
        id: String,
    },
}
fn decode<T: serde::de::DeserializeOwned>(value: String) -> Result<T, &'static str> {
    serde_json::from_value(serde_json::Value::String(value)).map_err(|_| "Invalid identifier")
}
fn now() -> Result<i64, &'static str> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .ok_or("Clock unavailable")
}
fn line() -> Result<String, &'static str> {
    use io::{BufRead, Read};
    let mut value = String::new();
    io::stdout().flush().map_err(|_| "Output unavailable")?;
    io::stdin()
        .lock()
        .take(1025)
        .read_line(&mut value)
        .map_err(|_| "Input unavailable")?;
    if value.len() > 1024 || !value.ends_with('\n') {
        return Err("Review cancelled");
    }
    Ok(value.trim().into())
}
fn select(count: usize) -> Result<usize, &'static str> {
    print!("Select option number (anything else cancels): ");
    let n: usize = line()?.parse().map_err(|_| "Review cancelled")?;
    if n == 0 || n > count {
        return Err("Review cancelled");
    }
    Ok(n - 1)
}
pub async fn run(command: ReviewCommand) -> Result<(), &'static str> {
    let (state, principal, task, id) = match command {
        ReviewCommand::List {
            state,
            principal,
            task,
        } => (state, principal, task, None),
        ReviewCommand::Respond {
            state,
            principal,
            task,
            id,
        } => (state, principal, task, Some(id)),
    };
    if id.is_some() && (!io::stdin().is_terminal() || !io::stdout().is_terminal()) {
        return Err("Review requires a local interactive terminal");
    }
    if !state.is_file() {
        return Err("Existing private state required");
    }
    let owner: PrincipalId = decode(principal)?;
    let task: TaskId = decode(task)?;
    let store = Store::open(&state)
        .await
        .map_err(|_| "Cannot open private state")?;
    let records = store
        .reviews(owner, task, now()?)
        .await
        .map_err(|_| "Cannot access task reviews")?;
    let Some(id) = id else {
        println!(
            "{}",
            serde_json::to_string_pretty(&records).map_err(|_| "Cannot encode reviews")?
        );
        return Ok(());
    };
    let id: ApprovalId = decode(id)?;
    let record = records
        .into_iter()
        .find(|r| r.id == id && r.state == "pending")
        .ok_or("Pending review unavailable")?;
    // JSON encoding escapes native terminal control characters. No rendered summaries.
    println!(
        "UNTRUSTED NATIVE REQUEST — review all fields before responding\n{}",
        serde_json::to_string_pretty(&record).map_err(|_| "Cannot encode review")?
    );
    let response = match &record.prompt.form {
        ReviewForm::Decisions { choices } => {
            for (i, c) in choices.iter().enumerate() {
                println!("{}: {:?}", i + 1, c);
            }
            ReviewResponse::Decision {
                decision: choices[select(choices.len())?],
            }
        }
        ReviewForm::Questions { questions } => {
            let mut answers = BTreeMap::new();
            for q in questions {
                println!(
                    "Question: {}",
                    serde_json::to_string(&q.question).map_err(|_| "Cannot encode question")?
                );
                for (i, o) in q.options.iter().enumerate() {
                    println!(
                        "{}: {}",
                        i + 1,
                        serde_json::to_string(o).map_err(|_| "Cannot encode option")?
                    );
                }
                answers.insert(
                    q.id.clone(),
                    q.options[select(q.options.len())?].label.clone(),
                );
            }
            ReviewResponse::Answers { answers }
        }
    };
    println!(
        "Response: {}",
        serde_json::to_string(&response).map_err(|_| "Cannot encode response")?
    );
    print!("Type request ID {id} to confirm: ");
    if line()? != id.to_string() {
        return Err("Review cancelled");
    }
    store
        .decide_review(owner, id, &response, now()?)
        .await
        .map_err(|_| "Review is no longer actionable or response is invalid")?;
    println!("Decision recorded; native delivery is not confirmed.");
    Ok(())
}
