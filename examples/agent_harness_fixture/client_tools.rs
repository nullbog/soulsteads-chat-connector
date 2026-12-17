//! Scripted agent-to-client operations. The agent never performs them itself.
use serde_json::{Value, json};
use std::path::Path;

const CONTENT: &str = "Disposable Soulsteads fixture.\n";

#[derive(Clone, Copy)]
pub(super) enum Operation {
    File,
    Terminal,
    KillTerminal,
}

#[derive(Clone, Copy)]
enum Stage {
    Write,
    Read,
    Start,
    Output,
    Wait,
    Kill,
    Release,
}

pub(super) struct ClientFlow {
    pub(super) prompt: Value,
    pub(super) request: u64,
    pub(super) tool_id: String,
    pub(super) cancelled: bool,
    next: Stage,
    terminal: Option<String>,
    file: Option<String>,
    cwd: String,
    kill: bool,
    passed: bool,
}

impl ClientFlow {
    pub(super) fn start(
        operation: Operation,
        cwd: &str,
        prompt: Value,
        tool_id: String,
        request: u64,
        sid: &str,
    ) -> (Self, Value) {
        let next = match operation {
            Operation::File => Stage::Write,
            Operation::Terminal | Operation::KillTerminal => Stage::Start,
        };
        let flow = Self {
            prompt,
            request,
            tool_id,
            cancelled: false,
            next,
            terminal: None,
            file: matches!(operation, Operation::File).then(|| {
                Path::new(cwd)
                    .join("soulsteads-fixture-output.txt")
                    .to_string_lossy()
                    .into_owned()
            }),
            cwd: cwd.to_owned(),
            kill: matches!(operation, Operation::KillTerminal),
            passed: true,
        };
        let packet = flow.request(sid);
        (flow, packet)
    }

    fn request(&self, sid: &str) -> Value {
        let body = &self.terminal;
        let (method, fields) = match self.next {
            Stage::Write => (
                "fs/write_text_file",
                json!({"path":self.file,"content":CONTENT}),
            ),
            Stage::Read => ("fs/read_text_file", json!({"path":self.file})),
            Stage::Start => (
                "terminal/create",
                json!({
                    "command":"printf", "args":["%s","fixture terminal output"],"cwd":self.cwd,"outputByteLimit":1024
                }),
            ),
            Stage::Output => ("terminal/output", json!({"terminalId":body})),
            Stage::Wait => ("terminal/wait_for_exit", json!({"terminalId":body})),
            Stage::Kill => ("terminal/kill", json!({"terminalId":body})),
            Stage::Release => ("terminal/release", json!({"terminalId":body})),
        };
        let mut params = fields;
        params["sessionId"] = sid.into();
        json!({"jsonrpc":"2.0","id":self.request,"method":method,"params":params})
    }

    /// Once a terminal exists, release it even if another call fails or the
    /// parent turn is cancelled. A client denial never becomes a success.
    pub(super) fn advance(
        &mut self,
        sid: &str,
        next_id: u64,
        packet: &Value,
    ) -> Result<Value, bool> {
        let success = packet.get("error").is_none() && packet["result"].is_object();
        if self.cancelled && matches!(self.next, Stage::Write | Stage::Read) {
            return Err(false);
        }
        self.next = match self.next {
            Stage::Write if success => Stage::Read,
            Stage::Write => return Err(false),
            Stage::Read => return Err(success && packet["result"]["content"] == CONTENT),
            Stage::Start if success => {
                self.terminal = packet["result"]["terminalId"]
                    .as_str()
                    .filter(|value| !value.is_empty() && value.len() <= 256)
                    .map(str::to_owned);
                if self.terminal.is_none() {
                    return Err(false);
                }
                if self.cancelled {
                    Stage::Release
                } else if self.kill {
                    Stage::Kill
                } else {
                    Stage::Output
                }
            }
            Stage::Start => return Err(false),
            Stage::Kill if success && !self.cancelled => Stage::Wait,
            Stage::Output if success && !self.cancelled => Stage::Wait,
            Stage::Wait => {
                self.passed &= success && (self.kill || packet["result"]["exitCode"] == 0);
                Stage::Release
            }
            Stage::Kill | Stage::Output => {
                self.passed = false;
                Stage::Release
            }
            Stage::Release => return Err(self.passed && success && !self.cancelled),
        };
        self.request = next_id;
        Ok(self.request(sid))
    }
}
