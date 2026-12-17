//! Offline, deliberately limited ACP v1 agent for host and connector QA.
#![forbid(unsafe_code)]

#[path = "client_tools.rs"]
mod client_tools;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use client_tools::{ClientFlow, Operation};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, Read, Write},
    time::Duration,
};

const MAX_FRAME: u64 = 1024 * 1024;
const MAX_SESSIONS: usize = 32;
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4n6DwHwAGYAJ/t9do/QAAAABJRU5ErkJggg==";

#[derive(Default)]
struct Agent {
    initialized: bool,
    client_tools: Value,
    client_workdir: Option<String>,
    replay_cwd: Option<String>,
    next_session: u32,
    next_request: u64,
    next_tool: u64,
    sessions: BTreeMap<String, Session>,
    exit: bool,
}

struct Session {
    cwd: String,
    mode: String,
    effort: String,
    last_reply: Option<String>,
    pending: Option<Pending>,
}

enum Pending {
    Client(ClientFlow),
    Wait {
        prompt: Value,
    },
    Permission {
        prompt: Value,
        request: u64,
        tool_id: String,
    },
}

impl Pending {
    fn into_prompt_id(self) -> Value {
        match self {
            Self::Wait { prompt } | Self::Permission { prompt, .. } => prompt,
            Self::Client(flow) => flow.prompt,
        }
    }
}

impl Agent {
    fn handle(&mut self, packet: Value) -> Vec<Value> {
        if packet["jsonrpc"] != "2.0" {
            return vec![error(Value::Null, -32600, "Invalid request")];
        }
        let id = packet.get("id").cloned();
        let params = &packet["params"];
        let Some(method) = packet["method"].as_str() else {
            return self.client_result(&packet);
        };
        if method == "session/cancel" {
            if let Some(sid) = params["sessionId"].as_str()
                && let Some(session) = self.sessions.get_mut(sid)
                && let Some(pending) = session.pending.take()
            {
                if let Pending::Client(mut flow) = pending {
                    if flow.cancelled {
                        session.pending = Some(Pending::Client(flow));
                        return Vec::new();
                    }
                    flow.cancelled = true;
                    let id = flow.prompt.clone();
                    session.pending = Some(Pending::Client(flow));
                    return vec![result(id, json!({"stopReason":"cancelled"}))];
                }
                return vec![result(
                    pending.into_prompt_id(),
                    json!({"stopReason":"cancelled"}),
                )];
            }
            return Vec::new();
        }
        let Some(id) = id else {
            return Vec::new();
        };
        if method == "initialize" {
            if params["protocolVersion"] != 1 {
                return vec![error(id, -32602, "Fixture supports ACP v1 only")];
            }
            self.initialized = true;
            self.client_tools = params["clientCapabilities"].clone();
            return vec![result(
                id,
                json!({
                    "protocolVersion":1,
                    "agentInfo":{"name":"soulsteads-fixture","title":"Soulsteads offline fixture","version":"0.1.0"},
                    "agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true,"embeddedContext":true},"sessionCapabilities":{"list":{}}}
                }),
            )];
        }
        if !self.initialized {
            return vec![error(id, -32000, "Initialize first")];
        }
        if method == "session/new" {
            let Some(cwd) = params["cwd"].as_str().filter(|s| s.len() <= 4096) else {
                return vec![error(id, -32602, "Missing working-directory label")];
            };
            if self.sessions.len() == MAX_SESSIONS {
                return vec![error(id, -32000, "Fixture session limit reached")];
            }
            self.next_session += 1;
            let sid = format!("fixture-{}", self.next_session);
            let session = Session {
                cwd: cwd.to_owned(),
                mode: "ask".into(),
                effort: "medium".into(),
                last_reply: None,
                pending: None,
            };
            let snapshot = session_description(&sid, &session);
            self.sessions.insert(sid, session);
            return vec![result(id, snapshot)];
        }
        if method == "session/list" {
            let filter = params["cwd"].as_str();
            let sessions: Vec<_> = self
                .sessions
                .iter()
                .filter(|(_, s)| filter.is_none_or(|f| f == s.cwd))
                .map(|(sid, s)| json!({"sessionId":sid,"cwd":s.cwd,"title":"Offline test session"}))
                .collect();
            return vec![result(id, json!({"sessions":sessions}))];
        }

        if !matches!(
            method,
            "session/load" | "session/prompt" | "session/set_mode" | "session/set_config_option"
        ) {
            return vec![error(id, -32601, "Unsupported fixture method")];
        }
        let Some(sid) = params["sessionId"].as_str() else {
            return vec![error(id, -32602, "Missing fixture session")];
        };
        if method == "session/load"
            && sid == "fixture-recovery"
            && !self.sessions.contains_key(sid)
            && self.sessions.len() < MAX_SESSIONS
            && let Some(cwd) = self.replay_cwd.as_ref()
            && params["cwd"].as_str() == Some(cwd.as_str())
        {
            // A fixed prerecorded session lets the host test reconnect/replay.
            self.sessions.insert(
                sid.to_owned(),
                Session {
                    cwd: cwd.clone(),
                    mode: "code".into(),
                    effort: "high".into(),
                    last_reply: Some("Recovered fixture transcript.".into()),
                    pending: None,
                },
            );
        }
        let Some(session) = self.sessions.get_mut(sid) else {
            return vec![error(id, -32602, "Unknown fixture session")];
        };
        if session.pending.is_some() {
            return vec![error(id, -32000, "Fixture session has an active prompt")];
        }
        match method {
            "session/load" => {
                if params["cwd"].as_str() != Some(session.cwd.as_str()) {
                    return vec![error(
                        id,
                        -32602,
                        "Fixture working-directory label does not match",
                    )];
                }
                let mut out = Vec::new();
                if let Some(text) = &session.last_reply {
                    out.push(chunk(sid, "agent_message_chunk", text));
                }
                out.push(result(id, session_description(sid, session)));
                out
            }
            "session/set_mode" => {
                let Some(mode @ ("ask" | "code")) = params["modeId"].as_str() else {
                    return vec![error(id, -32602, "Unknown fixture mode")];
                };
                session.mode = mode.into();
                vec![result(id, json!({}))]
            }
            "session/set_config_option" => {
                let Some(effort @ ("low" | "medium" | "high")) = params["value"].as_str() else {
                    return vec![error(id, -32602, "Unknown fixture effort")];
                };
                if params["configId"] != "effort" {
                    return vec![error(id, -32602, "Unknown fixture option")];
                }
                session.effort = effort.into();
                vec![result(id, json!({"configOptions": config(session)}))]
            }
            "session/prompt" => {
                let Some(blocks) = params["prompt"].as_array() else {
                    return vec![error(id, -32602, "Expected prompt blocks")];
                };
                let prompt_text = blocks
                    .iter()
                    .find(|b| b["type"] == "text")
                    .and_then(|b| b["text"].as_str())
                    .unwrap_or("");
                let scenario = if prompt_text.starts_with("fixture:media-verdict\n") {
                    "fixture:media-verdict"
                } else {
                    prompt_text.trim()
                };
                self.next_tool += 1;
                let tool_id = format!("fixture-tool-{}", self.next_tool);
                match scenario {
                    "fixture:cancel" => {
                        session.pending = Some(Pending::Wait { prompt: id });
                        vec![tool(sid, &tool_id, "in_progress")]
                    }
                    "fixture:approval" => {
                        self.next_request += 1;
                        let request = self.next_request;
                        session.pending = Some(Pending::Permission {
                            prompt: id,
                            request,
                            tool_id: tool_id.clone(),
                        });
                        vec![
                            tool(sid, &tool_id, "in_progress"),
                            json!({
                                "jsonrpc":"2.0","id":request,"method":"session/request_permission",
                                "params":{"sessionId":sid,"toolCall":{"toolCallId":tool_id,"title":"Fixture tool","kind":"execute","rawInput":{"command":"printf fixture-only"}},
                                "options":[{"optionId":"fixture-allow","name":"Allow once","kind":"allow_once"},
                                           {"optionId":"fixture-deny","name":"Deny once","kind":"reject_once"}]}
                            }),
                        ]
                    }
                    "fixture:fs" | "fixture:terminal" | "fixture:terminal-kill" => {
                        let operation = match scenario {
                            "fixture:fs" => Operation::File,
                            "fixture:terminal-kill" => Operation::KillTerminal,
                            _ => Operation::Terminal,
                        };
                        let advertised = if matches!(operation, Operation::File) {
                            self.client_tools["fs"]["readTextFile"] == true
                                && self.client_tools["fs"]["writeTextFile"] == true
                        } else {
                            self.client_tools["terminal"] == true
                        };
                        if !advertised
                            || self.client_workdir.as_deref() != Some(session.cwd.as_str())
                            || !std::path::Path::new(&session.cwd).is_absolute()
                        {
                            return vec![error(
                                id,
                                -32000,
                                "Client tools require advertised capabilities and an explicitly selected fixture directory",
                            )];
                        }
                        self.next_request += 1;
                        let (flow, request) = ClientFlow::start(
                            operation,
                            &session.cwd,
                            id,
                            tool_id.clone(),
                            self.next_request,
                            sid,
                        );
                        session.pending = Some(Pending::Client(flow));
                        vec![tool(sid, &tool_id, "in_progress"), request]
                    }
                    "fixture:parallel-tools" => {
                        self.next_tool += 1;
                        let other = format!("fixture-tool-{}", self.next_tool);
                        vec![
                            tool(sid, &tool_id, "pending"),
                            tool(sid, &other, "in_progress"),
                            update(
                                sid,
                                json!({"sessionUpdate":"tool_call_update","toolCallId":tool_id,"status":"in_progress"}),
                            ),
                            tool(sid, &other, "failed"),
                            tool(sid, &tool_id, "completed"),
                            chunk(
                                sid,
                                "agent_message_chunk",
                                "Fixture settled two independent tools.",
                            ),
                            done(id),
                        ]
                    }
                    "fixture:rpc-error" => vec![error(id, -32000, "Synthetic agent error")],
                    "fixture:disconnect" => {
                        self.exit = true;
                        vec![tool(sid, &tool_id, "in_progress")]
                    }
                    "fixture:tool-failed" => {
                        session.last_reply = Some("Fixture tool failed.".into());
                        vec![
                            tool(sid, &tool_id, "in_progress"),
                            tool(sid, &tool_id, "failed"),
                            chunk(sid, "agent_message_chunk", "Fixture tool failed."),
                            done(id),
                        ]
                    }
                    "fixture:long" => {
                        let text = "Fixture Markdown: **strong**, `literal_name`, and unicode ✓.\n"
                            .repeat(90);
                        session.last_reply = Some(text.clone());
                        vec![chunk(sid, "agent_message_chunk", &text), done(id)]
                    }
                    "fixture:media-verdict" => {
                        let text = media_verdict(blocks, prompt_text);
                        session.last_reply = Some(text.clone());
                        vec![chunk(sid, "agent_message_chunk", &text), done(id)]
                    }
                    "fixture:media" => {
                        let count = blocks.iter().filter(|b| b["type"] == "image").count();
                        let files = blocks.iter().filter(|b| b["type"] == "resource").count();
                        let text = format!(
                            "Fixture received {count} image block(s) and {files} embedded file(s)."
                        );
                        session.last_reply = Some(text.clone());
                        vec![
                            chunk(sid, "agent_message_chunk", &text),
                            update(
                                sid,
                                json!({
                                    "sessionUpdate":"agent_message_chunk",
                                    "content":{"type":"image","mimeType":"image/png","data":PNG}
                                }),
                            ),
                            update(
                                sid,
                                json!({
                                    "sessionUpdate":"agent_message_chunk",
                                    "content":{"type":"resource","resource":{
                                        "uri":"urn:soulsteads:fixture:report.txt","mimeType":"text/plain",
                                        "text":"Offline fixture report. No tools were executed."
                                    }}
                                }),
                            ),
                            done(id),
                        ]
                    }
                    _ => {
                        session.last_reply = Some("Fixture **complete**.".into());
                        vec![
                            update(
                                sid,
                                json!({
                                    "sessionUpdate":"available_commands_update",
                                    "availableCommands":[{"name":"reasoning","description":"Set fixture reasoning effort","input":{"hint":"low | medium | high"}}]
                                }),
                            ),
                            update(
                                sid,
                                json!({
                                    "sessionUpdate":"plan","entries":[{"content":"Produce offline fixture","priority":"medium","status":"in_progress"}]
                                }),
                            ),
                            chunk(
                                sid,
                                "agent_thought_chunk",
                                "Synthetic progress (not model reasoning).",
                            ),
                            tool(sid, &tool_id, "in_progress"),
                            tool(sid, &tool_id, "completed"),
                            chunk(sid, "agent_message_chunk", "Fixture "),
                            chunk(sid, "agent_message_chunk", "**complete**."),
                            done(id),
                        ]
                    }
                }
            }
            _ => unreachable!(),
        }
    }

    fn client_result(&mut self, packet: &Value) -> Vec<Value> {
        let Some(request) = packet["id"].as_u64() else {
            return Vec::new();
        };
        let Some((sid, session)) = self.sessions.iter_mut().find(|(_, s)| match &s.pending {
            Some(Pending::Permission { request: r, .. }) => request == *r,
            Some(Pending::Client(flow)) => request == flow.request,
            _ => false,
        }) else {
            return Vec::new();
        };
        if let Some(Pending::Client(flow)) = session.pending.as_mut() {
            self.next_request += 1;
            match flow.advance(sid, self.next_request, packet) {
                Ok(next) => return vec![next],
                Err(passed) => {
                    let Some(Pending::Client(flow)) = session.pending.take() else {
                        return Vec::new();
                    };
                    if flow.cancelled {
                        return Vec::new();
                    }
                    let (status, text) = if passed {
                        ("completed", "Fixture client operation succeeded.")
                    } else {
                        ("failed", "Fixture client operation was denied or failed.")
                    };
                    session.last_reply = Some(text.into());
                    return vec![
                        tool(sid, &flow.tool_id, status),
                        chunk(sid, "agent_message_chunk", text),
                        done(flow.prompt),
                    ];
                }
            }
        }
        let Some(Pending::Permission {
            prompt, tool_id, ..
        }) = session.pending.take()
        else {
            return Vec::new();
        };
        let allowed = packet["result"]["outcome"]["outcome"] == "selected"
            && packet["result"]["outcome"]["optionId"] == "fixture-allow";
        let (status, text) = if allowed {
            ("completed", "Fixture approval accepted; nothing executed.")
        } else {
            (
                "failed",
                "Fixture approval denied or cancelled; nothing executed.",
            )
        };
        session.last_reply = Some(text.into());
        vec![
            tool(sid, &tool_id, status),
            chunk(sid, "agent_message_chunk", text),
            done(prompt),
        ]
    }
}

fn config(session: &Session) -> Value {
    json!([{"id":"effort","name":"Reasoning effort","category":"thought_level","type":"select",
        "currentValue":session.effort,"options":[{"value":"low","name":"Low"},
        {"value":"medium","name":"Medium"},{"value":"high","name":"High"}]}])
}

const FIXTURE_TXT: &[u8] = b"Offline fixture input.\n";
const MEDIA_VERDICT_LIMIT: usize = 128 * 1024;
const PNG_HEADER: &[u8] = b"\x89PNG\r\n\x1a\n";

enum MediaVerdict {
    Exact { size: usize, hash: String },
    Different { size: usize, hash: String },
    Missing,
    Invalid,
}

impl MediaVerdict {
    fn classify(actual: &[u8], expected: &[u8]) -> Self {
        if actual.is_empty() || actual.len() > MEDIA_VERDICT_LIMIT {
            return Self::Invalid;
        }
        let hash = format!("{:x}", Sha256::digest(actual));
        if actual == expected {
            Self::Exact {
                size: actual.len(),
                hash,
            }
        } else {
            Self::Different {
                size: actual.len(),
                hash,
            }
        }
    }

    fn evidence(&self) -> (&'static str, usize, &str) {
        match self {
            Self::Exact { size, hash } => ("exact", *size, hash),
            Self::Different { size, hash } => ("different", *size, hash),
            Self::Missing => ("missing", 0, "none"),
            Self::Invalid => ("invalid", 0, "none"),
        }
    }
}

fn media_verdict(blocks: &[Value], prompt_text: &str) -> String {
    let mut images = blocks.iter().filter(|block| block["type"] == "image");
    let png = match (images.next(), images.next()) {
        (None, _) => MediaVerdict::Missing,
        (Some(block), None) if block["mimeType"] == "image/png" => {
            match (
                block["data"].as_str().and_then(decode_media),
                STANDARD.decode(PNG),
            ) {
                (Some(actual), Ok(expected)) if actual.starts_with(PNG_HEADER) => {
                    MediaVerdict::classify(&actual, &expected)
                }
                _ => MediaVerdict::Invalid,
            }
        }
        _ => MediaVerdict::Invalid,
    };

    let mut resources = blocks.iter().filter(|block| block["type"] == "resource");
    let projected = prompt_text != "fixture:media-verdict";
    let txt = match (resources.next(), resources.next()) {
        (None, _) if projected => verify_mattermost_projection(prompt_text),
        (None, _) => MediaVerdict::Missing,
        (Some(block), None) if !projected => {
            let resource = &block["resource"];
            if !resource["mimeType"].is_null() && resource["mimeType"] != "text/plain" {
                MediaVerdict::Invalid
            } else {
                match (resource["text"].as_str(), resource["blob"].as_str()) {
                    (Some(text), None) => MediaVerdict::classify(text.as_bytes(), FIXTURE_TXT),
                    (None, Some(blob)) => match decode_media(blob) {
                        Some(bytes) if std::str::from_utf8(&bytes).is_ok() => {
                            MediaVerdict::classify(&bytes, FIXTURE_TXT)
                        }
                        _ => MediaVerdict::Invalid,
                    },
                    _ => MediaVerdict::Invalid,
                }
            }
        }
        _ => MediaVerdict::Invalid,
    };
    let (png, png_bytes, png_sha256) = png.evidence();
    let (txt, txt_bytes, txt_sha256) = txt.evidence();
    format!(
        "fixture_media_verdict:v1 png={png} png_bytes={png_bytes} png_sha256={png_sha256} txt={txt} txt_bytes={txt_bytes} txt_sha256={txt_sha256}"
    )
}

fn verify_mattermost_projection(prompt: &str) -> MediaVerdict {
    const PREFIX: &str = "fixture:media-verdict\n\n--- Mattermost text attachment: ";
    const END: &str = "\n--- End Mattermost text attachment ---";
    let Some((header, rest)) = prompt
        .strip_prefix(PREFIX)
        .and_then(|text| text.split_once('\n'))
    else {
        return MediaVerdict::Invalid;
    };
    let Some(name) = header.strip_suffix(" ---") else {
        return MediaVerdict::Invalid;
    };
    if name.is_empty()
        || name.len() > 255
        || name
            .chars()
            .any(|ch| ch.is_control() || ch == '/' || ch == '\\')
    {
        return MediaVerdict::Invalid;
    }
    let Some(body) = rest.strip_suffix(END) else {
        return MediaVerdict::Invalid;
    };
    if body.contains(END) {
        return MediaVerdict::Invalid;
    }
    MediaVerdict::classify(body.as_bytes(), FIXTURE_TXT)
}

fn decode_media(data: &str) -> Option<Vec<u8>> {
    if data.len() > MEDIA_VERDICT_LIMIT.div_ceil(3) * 4 {
        return None;
    }
    STANDARD.decode(data).ok()
}

fn session_description(sid: &str, session: &Session) -> Value {
    json!({"sessionId":sid,
        "modes":{"currentModeId":session.mode,"availableModes":[{"id":"ask","name":"Ask"},{"id":"code","name":"Code"}]},
        "configOptions": config(session)})
}
fn result(id: Value, value: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":value})
}
fn done(id: Value) -> Value {
    result(id, json!({"stopReason":"end_turn"}))
}
fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
fn update(sid: &str, event: Value) -> Value {
    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":event}})
}
fn chunk(sid: &str, kind: &str, text: &str) -> Value {
    update(
        sid,
        json!({"sessionUpdate":kind,"content":{"type":"text","text":text}}),
    )
}
fn tool(sid: &str, tool_id: &str, status: &str) -> Value {
    let mut event =
        json!({"sessionUpdate":"tool_call_update","toolCallId":tool_id,"status":status});
    if matches!(status, "in_progress" | "pending") {
        event["sessionUpdate"] = "tool_call".into();
        event["title"] = "Fixture tool".into();
        event["kind"] = "execute".into();
        event["rawInput"] = json!({"command":"printf fixture-only"});
    } else {
        event["rawOutput"] = json!({"stdout":"Synthetic stdout (nothing ran)"});
        event["content"] =
            json!([{"type":"content","content":{"type":"text","text":"Synthetic tool output"}}]);
    }
    update(sid, event)
}
fn run(input: impl BufRead, mut output: impl Write, pace: Duration) -> io::Result<()> {
    let mut input = input;
    let mut agent = Agent {
        client_workdir: std::env::var("SOULSTEADS_FIXTURE_CLIENT_WORKDIR").ok(),
        replay_cwd: std::env::var("SOULSTEADS_FIXTURE_REPLAY_CWD").ok(),
        ..Agent::default()
    };
    let mut line = Vec::new();
    loop {
        line.clear();
        let count = input
            .by_ref()
            .take(MAX_FRAME + 1)
            .read_until(b'\n', &mut line)?;
        if count == 0 {
            return Ok(());
        }
        if count as u64 > MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Fixture frame too large",
            ));
        }
        let messages = match serde_json::from_slice(&line) {
            Ok(packet) => agent.handle(packet),
            Err(_) => vec![error(Value::Null, -32700, "Parse error")],
        };
        for message in messages {
            serde_json::to_writer(&mut output, &message)?;
            output.write_all(b"\n")?;
            output.flush()?;
            if message["method"] == "session/update" && !pace.is_zero() {
                std::thread::sleep(pace);
            }
        }
        if agent.exit {
            return Ok(());
        }
    }
}

/// Drive the same fixture state machine from the development-only WebChat
/// bench, with no process launches or client-side operations in the bench.
#[allow(dead_code)]
pub(crate) fn fixture_frames(scenario: &str) -> Vec<Value> {
    let mut agent = Agent::default();
    for request in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}),
        json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/fixture-web","mcpServers":[]}}),
    ] {
        agent.handle(request);
    }
    agent.handle(
        json!({"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{
            "sessionId":"fixture-1","prompt":[{"type":"text","text":scenario}]
        }}),
    )
}

fn main() -> io::Result<()> {
    let pace_ms = std::env::var("SOULSTEADS_FIXTURE_PACE_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
        .min(1000);
    run(
        io::stdin().lock(),
        io::stdout().lock(),
        Duration::from_millis(pace_ms),
    )
}
