//! A projection of ACP v1 tool updates for chat display, not an ACP client.
use super::{ToolKind, ToolStatus, ToolUpdate, Turn, TurnDelivery};
use crate::Error;
use serde_json::Value;

/// Host-approved display text for an ACP tool update. Raw ACP titles,
/// arguments, output, and content are never used as previews by the adapter.
/// The active turn's display policy still applies.
#[derive(Clone, Copy, Default)]
pub struct AcpToolPreview<'a> {
    /// A stable, namespaced repeat-group identity known to the host; ACP v1
    /// does not supply one. Omit to keep distinct tool IDs on separate rows.
    pub repeat_group: Option<&'a str>,
    pub command: Option<&'a str>,
    pub input: Option<&'a str>,
    pub output: Option<&'a str>,
    /// Optional exit status from the host's tool adapter, not parsed from logs.
    pub exit_code: Option<i32>,
}

impl Turn<'_> {
    /// Format the routed `params.update` object of an ACP v1 `session/update`
    /// notification. The host must authenticate, match the session to this
    /// turn, and bound JSON message size before parsing. This method does not
    /// handle permissions or run tools. Non-tool updates and deltas for
    /// unknown call IDs return `Ok(None)`.
    pub async fn handle_acp_tool_update(
        &mut self,
        update: &Value,
        preview: AcpToolPreview<'_>,
    ) -> Result<Option<TurnDelivery>, Error> {
        let Some(initial) = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .and_then(|event| match event {
                "tool_call" => Some(true),
                "tool_call_update" => Some(false),
                _ => None,
            })
        else {
            return Ok(None);
        };
        if self.finished {
            return Err(Error::TurnClosed);
        }
        let id = update
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|value| {
                !value.is_empty() && value.len() <= 1024 && !value.chars().any(char::is_control)
            })
            .ok_or(Error::Payload)?;
        let old = self.calls.iter().find(|call| call.id == id);
        if !initial && old.is_none() {
            return Ok(None);
        }
        let kind = optional_string(update, "kind")?.and_then(acp_kind);
        let status = optional_string(update, "status")?
            .and_then(acp_status)
            .or_else(|| old.map(|call| call.status))
            .unwrap_or(ToolStatus::Pending);
        let tool = ToolUpdate {
            id,
            name: "",
            status,
            repeat_group: preview.repeat_group,
            command: preview.command,
            input: preview.input,
            output: preview.output,
            exit_code: preview.exit_code,
        };
        if let Some(page) = self.apply_with_kind(tool, kind)?
            && self.chat.supports_tool_edits()
        {
            self.publish(page).await?;
        }
        Ok(Some(TurnDelivery::Activity))
    }
}

fn optional_string<'a>(update: &'a Value, field: &str) -> Result<Option<&'a str>, Error> {
    match update.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_str().map(Some).ok_or(Error::Payload),
    }
}

fn acp_kind(kind: &str) -> Option<ToolKind> {
    Some(match kind {
        "execute" => ToolKind::Terminal,
        "read" => ToolKind::Read,
        "edit" => ToolKind::Edit,
        "delete" => ToolKind::Delete,
        "move" => ToolKind::Move,
        "search" => ToolKind::Search,
        "think" => ToolKind::Plan,
        "fetch" => ToolKind::Web,
        "switch_mode" | "other" => ToolKind::Other,
        _ => return None,
    })
}

fn acp_status(status: &str) -> Option<ToolStatus> {
    Some(match status {
        "pending" => ToolStatus::Pending,
        "in_progress" => ToolStatus::Running,
        "completed" => ToolStatus::Completed,
        "failed" => ToolStatus::Failed,
        _ => return None,
    })
}
