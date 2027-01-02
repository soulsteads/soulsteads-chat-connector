use serde::{Deserialize, Serialize};
use soulsteads_chat_connector::{
    AgentEvent, Error, Message, ToolDisplay, ToolUpdate, Turn, TurnDelivery, format::ToolStatus,
    web::WebChat,
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

const SCENARIO_ACTOR: &str = "browser-scenario";

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Scenario {
    Happy,
    Parallel,
    ToolFailed,
    Long,
    RpcError,
    Disconnect,
}

impl Scenario {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Happy => "Formatting",
            Self::Parallel => "Parallel tools",
            Self::ToolFailed => "Failed tool",
            Self::Long => "Long streaming reply",
            Self::RpcError => "Agent RPC error",
            Self::Disconnect => "Agent disconnect",
        }
    }

    const fn prompt(self) -> &'static str {
        match self {
            Self::Happy => "fixture:happy",
            Self::Parallel => "fixture:parallel-tools",
            Self::ToolFailed => "fixture:tool-failed",
            Self::Long => "fixture:long",
            Self::RpcError => "fixture:rpc-error",
            Self::Disconnect => "fixture:disconnect",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Queued,
    Running,
    Passed,
    Failed,
}

#[derive(Clone, Serialize)]
pub(super) struct Report {
    id: String,
    scenario: Scenario,
    label: &'static str,
    status: Status,
    checks: Vec<Check>,
}

#[derive(Clone, Serialize)]
struct Check {
    label: &'static str,
    passed: bool,
}

#[derive(Clone, Default)]
pub(super) struct Bench {
    latest: Arc<Mutex<Option<Report>>>,
}

impl Bench {
    pub(super) fn latest(&self) -> Result<Option<Report>, Error> {
        self.latest
            .lock()
            .map(|report| report.clone())
            .map_err(|_| Error::Transport)
    }

    pub(super) fn start(&self, chat: &WebChat, scenario: Scenario) -> Result<String, Error> {
        let mut latest = self.latest.lock().map_err(|_| Error::Transport)?;
        if latest
            .as_ref()
            .is_some_and(|report| matches!(report.status, Status::Queued | Status::Running))
        {
            return Err(Error::GatewayBackpressure);
        }
        let id = chat.submit(SCENARIO_ACTOR, scenario.label())?;
        *latest = Some(Report {
            id: id.clone(),
            scenario,
            label: scenario.label(),
            status: Status::Queued,
            checks: Vec::new(),
        });
        Ok(id)
    }

    pub(super) async fn handle(&self, chat: &WebChat, event: &Message) -> bool {
        if event.sender_id() != SCENARIO_ACTOR {
            return false;
        }
        let scenario = {
            let Ok(mut latest) = self.latest.lock() else {
                return true;
            };
            let Some(report) = latest
                .as_mut()
                .filter(|report| report.id == event.event_id())
            else {
                return true;
            };
            report.status = Status::Running;
            report.scenario
        };
        let result = verify_turn(chat, event, scenario).await;
        let checks = chat.stop_typing(event).and(result).unwrap_or_else(|_| {
            vec![Check {
                label: "Provider accepted the full turn",
                passed: false,
            }]
        });
        if let Ok(mut latest) = self.latest.lock()
            && let Some(report) = latest
                .as_mut()
                .filter(|report| report.id == event.event_id())
        {
            report.status = if checks.iter().all(|check| check.passed) {
                Status::Passed
            } else {
                Status::Failed
            };
            report.checks = checks;
        }
        true
    }
}

async fn verify_turn(
    chat: &WebChat,
    event: &Message,
    scenario: Scenario,
) -> Result<Vec<Check>, Error> {
    let start = event
        .event_id()
        .parse::<u64>()
        .map_err(|_| Error::Payload)?;
    let mut turn = Turn::new(chat, event, ToolDisplay::default());
    let mut checks = Vec::new();
    turn.handle(AgentEvent::Typing).await?;
    checks.push(Check {
        label: "Typing appeared on the provider",
        passed: chat.snapshot_after(start)?.typing,
    });
    pause(600).await;
    let frames = super::agent_fixture::fixture_frames(scenario.prompt());
    let mut active = 0;
    let mut finished_tools = 0;
    let mut failed_tools = 0;
    let mut tool_row_id = None;
    let mut tool_row_stayed = true;
    let mut chunk_row_id = None;
    let mut chunk_row_stayed = true;
    let mut chunk_count = 0;
    let mut saw_end = false;
    let mut saw_error = false;

    for frame in frames {
        if frame["error"].is_object() {
            saw_error = true;
            continue;
        }
        if frame["result"]["stopReason"].as_str() == Some("end_turn") {
            saw_end = true;
            continue;
        }
        let event_update = &frame["params"]["update"];
        match event_update["sessionUpdate"].as_str() {
            Some("tool_call" | "tool_call_update") => {
                let id = event_update["toolCallId"].as_str().ok_or(Error::Payload)?;
                let status = match event_update["status"].as_str() {
                    Some("pending") => {
                        active += 1;
                        ToolStatus::Pending
                    }
                    Some("in_progress") => {
                        active += 1;
                        ToolStatus::Running
                    }
                    Some("completed") => {
                        finished_tools += 1;
                        ToolStatus::Completed
                    }
                    Some("failed") => {
                        failed_tools += 1;
                        ToolStatus::Failed
                    }
                    _ => return Err(Error::Payload),
                };
                let mut update = ToolUpdate::new(id, "exec_command", status);
                update.command = event_update["rawInput"]["command"].as_str();
                update.output = event_update["rawOutput"]["stdout"].as_str();
                turn.handle(AgentEvent::Tool(update)).await?;
                let snapshot = chat.snapshot_after(start)?;
                let row = snapshot
                    .messages
                    .iter()
                    .find(|row| row.in_reply_to.as_deref() == Some(event.event_id()))
                    .ok_or(Error::Payload)?;
                if let Some(id) = tool_row_id {
                    tool_row_stayed &= id == row.id;
                } else {
                    tool_row_id = Some(row.id);
                }
                pause(510).await;
            }
            Some("agent_message_chunk") => {
                let text = event_update["content"]["text"]
                    .as_str()
                    .ok_or(Error::Payload)?;
                // For long text, deliberately split one ACP update into multiple Web
                // deliveries at line boundaries to exercise in-place Web streaming.
                let splits: Vec<&str> = if matches!(scenario, Scenario::Long) {
                    let split = text
                        .char_indices()
                        .find(|(offset, ch)| *offset > 1500 && *ch == '\n')
                        .map(|(offset, _)| offset + 1)
                        .ok_or(Error::Payload)?;
                    vec![&text[..split], &text[split..]]
                } else {
                    vec![text]
                };
                for chunk in splits {
                    let cursor = chat.snapshot_after(start)?.cursor;
                    turn.handle(AgentEvent::TextDelta(chunk)).await?;
                    let snapshot = chat.snapshot_after(cursor)?;
                    let row = snapshot
                        .messages
                        .iter()
                        .find(|row| row.in_reply_to.as_deref() == Some(event.event_id()))
                        .ok_or(Error::Payload)?;
                    if let Some(id) = chunk_row_id {
                        chunk_row_stayed &= id == row.id;
                    } else {
                        chunk_row_id = Some(row.id);
                    }
                    chunk_count += 1;
                    pause(700).await;
                }
            }
            _ => {} // Other ACP capabilities are outside this presentation fixture.
        }
    }

    let expect_interrupt = matches!(scenario, Scenario::Disconnect | Scenario::RpcError);
    if expect_interrupt {
        turn.handle(AgentEvent::Interrupted).await?;
        let snapshot = chat.snapshot_after(start)?;
        // The same snapshot may include ordinary messages and replies that
        // finished while this scenario was waiting in the inbox.
        let mut replies = snapshot
            .messages
            .iter()
            .filter(|row| row.in_reply_to.as_deref() == Some(event.event_id()));
        checks.push(Check {
            label: "The expected ACP fault ended without inventing a final reply",
            passed: !saw_end
                && chunk_row_id.is_none()
                && if matches!(scenario, Scenario::Disconnect) {
                    !saw_error && replies.any(|row| row.text.contains("incomplete"))
                } else {
                    saw_error && replies.next().is_none()
                },
        });
        return Ok(checks);
    }

    let finished = turn.handle(AgentEvent::Final("")).await?;
    let snapshot = chat.snapshot_after(start)?;
    let reply = snapshot
        .messages
        .iter()
        .find(|row| Some(row.id) == chunk_row_id);
    let expected = match scenario {
        Scenario::Happy => reply.is_some_and(|row| {
            row.formatted_html
                .as_deref()
                .is_some_and(|html| html.contains("<b>complete</b>"))
        }),
        Scenario::Parallel => reply.is_some_and(|row| row.text.contains("two independent tools")),
        Scenario::ToolFailed => reply.is_some_and(|row| row.text.contains("Fixture tool failed")),
        Scenario::Long => reply.is_some_and(|row| {
            row.text.contains("literal_name") && row.text.chars().count() > 3000
        }),
        Scenario::RpcError | Scenario::Disconnect => false,
    };
    checks.push(Check {
        label: "Fixture completion and reply matched in the provider",
        passed: saw_end && !saw_error && expected && !snapshot.typing
            && matches!(finished, TurnDelivery::Finished {reply: Some(receipt), activity_error: None}
                if Some(receipt.message_id.as_str()) == chunk_row_id.map(|id| id.to_string()).as_deref()),
    });
    if active > 0 {
        let notice = snapshot
            .messages
            .iter()
            .find(|row| Some(row.id) == tool_row_id);
        checks.push(Check {
            label: "Tool states updated one notice without leaking stdout",
            passed: tool_row_stayed
                && notice.is_some_and(|row| {
                    (finished_tools == 0 || row.text.contains("completed"))
                        && (failed_tools == 0 || row.text.contains("failed"))
                        && !row.text.contains("Synthetic stdout")
                }),
        });
    }
    if matches!(scenario, Scenario::Happy | Scenario::Long) {
        checks.push(Check {
            label: "Web streaming changed one reply row across chunks",
            passed: chunk_row_stayed && chunk_count > 1,
        });
    }
    Ok(checks)
}

async fn pause(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}
