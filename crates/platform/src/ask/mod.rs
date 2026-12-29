//! Chỉ tạo luồng khi gửi. Luồng điều phối giữ Job để dừng được cả khi stdout đang chờ.
use pilune_core::t;
use crate::{http, quota, secrets, worker};
use pilune_core::{
    ask::{Request, Update},
    config::{Api, ChatConfig, Provider},
    msg::{Emit, Event},
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, CREATE_SUSPENDED,
};

type Result<T> = std::result::Result<T, &'static str>;
const LIMIT: usize = 4 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(120);
const TICK: Duration = Duration::from_millis(50);
fn network() -> &'static str { t!("Chưa nhận được phản hồi, hãy kiểm tra mạng rồi thử lại.", "No reply. Check your connection and try again") }
fn login() -> &'static str { t!("Hãy đăng nhập lại hoặc kiểm tra khoá API.", "Sign in again or check your API key") }
fn quota_error() -> &'static str { t!("Đã hết hạn mức, bạn thử lại sau nhé.", "Usage limit reached. Try later") }
fn failed() -> &'static str { t!("Không thể trả lời, hãy kiểm tra đăng nhập và cấu hình AI.", "Check your sign-in and AI settings") }
fn long() -> &'static str { t!("Câu trả lời quá dài nên đã dừng.", "Reply too long. Stopped") }
fn reason(raw: &str) -> &'static str {
    let s = raw.to_ascii_lowercase();
    if ["quota", "rate_limit", "rate limit", "usage limit", "429"]
        .iter()
        .any(|t| s.contains(t))
    {
        quota_error()
    } else if ["auth", "login", "log in", "sign in", "401", "403"]
        .iter()
        .any(|t| s.contains(t))
    {
        login()
    } else if ["network", "connect", "timeout"]
        .iter()
        .any(|t| s.contains(t))
    {
        network()
    } else {
        failed()
    }
}

#[derive(Default)]
struct Decoder {
    line: Vec<u8>,
    seen: bool,
    bytes: usize,
}
impl Decoder {
    fn feed(&mut self, buf: &[u8], out: &mut impl FnMut(&str)) -> Result<()> {
        self.bytes += buf.len();
        if self.bytes > LIMIT {
            return Err(long());
        }
        for part in buf.split_inclusive(|b| *b == b'\n') {
            self.line.extend_from_slice(part);
            if !part.ends_with(b"\n") {
                continue;
            }
            let line = std::str::from_utf8(&self.line).map_err(|_| failed())?.trim();
            let data = line.strip_prefix("data:").unwrap_or(line).trim();
            if data.starts_with('{') {
                let v: Value = serde_json::from_str(data).map_err(|_| failed())?;
                let kind = v["type"].as_str().unwrap_or("");
                if matches!(kind, "error" | "turn.failed")
                    || v["is_error"] == true
                    || !v["error"].is_null()
                {
                    return Err(reason(data));
                }
                let text = match kind {
                    "stream_event" => &v["event"]["delta"]["text"],
                    "content_block_delta" => &v["delta"]["text"],
                    "item.completed" if v["item"]["type"] == "agent_message" => &v["item"]["text"],
                    "result" if !self.seen => &v["result"],
                    _ => &v["choices"][0]["delta"]["content"],
                };
                if let Some(t) = text.as_str().filter(|t| !t.is_empty()) {
                    self.seen = true;
                    out(t)
                }
            }
            self.line.clear();
        }
        Ok(())
    }
}
pub struct Run(Arc<AtomicBool>);
impl Drop for Run {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
pub fn start(c: ChatConfig, req: Request, emit: Emit) -> Run {
    let stop = Arc::new(AtomicBool::new(false));
    let run = Run(stop.clone());
    if !c.enabled {
        return run;
    }
    worker::aside(move || {
        let mut pending = String::new();
        let mut last = Instant::now();
        let mut total = 0;
        let mut decoder = Decoder::default();
        let send = |text, done, error| {
            emit(Event::Chat(Update {
                id: req.id,
                text,
                done,
                error,
            }))
        };
        let mut feed = |b: &[u8]| {
            if stop.load(Ordering::Acquire) {
                return Err(failed());
            }
            decoder.feed(b, &mut |s| {
                total += s.len();
                if total <= 65536 {
                    pending.push_str(s)
                }
            })?;
            if total > 65536 {
                return Err(long());
            }
            // Codex exec có thể chỉ xuất một item.completed cho toàn bộ tin.
            if c.provider == Provider::Codex && pending.len() > 100 {
                let chunk = (pending.chars().count() / 16).max(64);
                let mut rest = pending.as_str();
                while let Some((at, _)) = rest.char_indices().nth(chunk) {
                    std::thread::sleep(TICK.saturating_sub(last.elapsed()));
                    if stop.load(Ordering::Acquire) {
                        return Err(failed());
                    }
                    send(rest[..at].into(), false, None);
                    last = Instant::now();
                    rest = &rest[at..];
                }
                pending = rest.to_owned();
            }
            if last.elapsed() >= TICK && !pending.is_empty() {
                send(std::mem::take(&mut pending), false, None);
                last = Instant::now();
            }
            Ok(())
        };
        let result = match c.provider {
            Provider::ApiKey => api(&c, &req, &mut feed),
            _ => cli(&c, &req, &stop, &mut feed),
        }
        .and_then(|_| feed(b"\n"));
        std::thread::sleep(TICK.saturating_sub(last.elapsed()));
        if !stop.load(Ordering::Acquire) {
            send(
                pending,
                true,
                result.err().or((!decoder.seen).then_some(failed())),
            )
        }
    });
    run
}

fn messages(req: &Request) -> Vec<Value> {
    req.messages
        .iter()
        .map(|(user, s)| json!({"role":if *user{"user"}else{"assistant"},"content":s}))
        .collect()
}
fn api(c: &ChatConfig, req: &Request, feed: &mut impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    if !http::parse_url(&c.address).is_ok_and(|u| u.secure) || c.model.trim().is_empty() {
        return Err(t!("Hãy nhập địa chỉ HTTPS đầy đủ và tên model trong Cài đặt.", "Enter a full HTTPS URL and model in Settings"));
    }
    let key = secrets::get("chat", &c.address).ok_or(login())?;
    let token = format!("Bearer {key}");
    let mut headers = vec![
        ("Content-Type", "application/json"),
        ("Accept", "text/event-stream"),
    ];
    match c.api {
        Api::Anthropic => headers.extend([
            ("x-api-key", key.as_str()),
            ("anthropic-version", "2023-06-01"),
        ]),
        Api::Openai => headers.push(("Authorization", token.as_str())),
    }
    let body = json!({"model":c.model,"messages":messages(req),"stream":true,"max_tokens":4096})
        .to_string();
    let mut err = None;
    let reply = http::stream(
        "POST",
        &c.address,
        &headers,
        Some(body.as_bytes()),
        LIMIT,
        TIMEOUT,
        http::Redirects::Never,
        |status, b| {
            if status == 200
                && let Err(e) = feed(b)
            {
                err = Some(e);
                return Err(std::io::Error::other(e));
            }
            Ok(())
        },
    )
    .map_err(|_| err.unwrap_or(network()))?;
    match reply.status {
        200 => Ok(()),
        401 | 403 => Err(login()),
        429 => Err(quota_error()),
        _ => Err(failed()),
    }
}

fn cli(
    c: &ChatConfig,
    req: &Request,
    stop: &AtomicBool,
    feed: &mut impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let source = c.provider;
    let model = c.cli_model().trim();
    if !model.is_empty() {
        pilune_core::ask::valid_cli_model_name(model)?;
        if source == Provider::ClaudeCode && !pilune_core::ask::CLAUDE_CODE_MODELS.contains(&model) {
            return Err(failed());
        }
    }
    let (tool, args): (&str, &[&str]) = if source == Provider::ClaudeCode {
        (
            "claude",
            &[
                "-p",
                "--verbose",
                "--output-format",
                "stream-json",
                "--include-partial-messages",
                "--no-session-persistence",
                "--strict-mcp-config",
                "--setting-sources",
                "",
                "--tools",
                "",
                "--system-prompt",
                "Answer only the last user message. No tools.",
            ],
        )
    } else {
        (
            "codex",
            &[
                "exec",
                "--json",
                "--ephemeral",
                "--ignore-user-config",
                "--no-read-memories",
                "--no-subagents",
                "--skip-git-repo-check",
                "--sandbox",
                "read-only",
                "--web-search",
                "disabled",
                "--disable",
                "shell_tool",
                "--disable",
                "unified_exec",
                "--disable",
                "view_image",
                "--disable",
                "image_generation",
                "--disable",
                "hooks",
                "--disable",
                "plugins",
                "--disable",
                "multi_agent",
                "--disable",
                "multi_agent_v2",
                "--disable",
                "apps",
            ],
        )
    };
    let mut args = args.to_vec();
    if !model.is_empty() {
        args.extend(["--model", model]);
    }
    if source == Provider::Codex {
        args.push("-");
    }
    let path = quota::find(tool).ok_or(t!("Không tìm thấy chương trình AI đã chọn trên máy.", "Selected AI tool not found"))?;
    let dir = quota::empty_dir().ok_or(failed())?;
    let result = (|| {
        let job = quota::job().ok_or(failed())?;
        let mut child = Command::new(path)
            .args(args)
            .current_dir(&dir)
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("OPENAI_API_KEY")
            .env_remove("CODEX_API_KEY")
            .creation_flags((CREATE_SUSPENDED | CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS).0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| failed())?;
        if quota::attach(&job, &child).is_none() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failed());
        }
        let mut stdin = child.stdin.take().ok_or(failed())?;
        let mut stdout = child.stdout.take().ok_or(failed())?;
        let input = format!(
            "Answer the last user message in this JSON conversation. Do not use tools.\n{}",
            Value::Array(messages(req))
        );
        worker::aside(move || {
            let _ = stdin.write_all(input.as_bytes());
        });
        let (tx, rx) = mpsc::sync_channel(8);
        worker::aside(move || {
            let mut b = [0; 8192];
            while let Ok(n) = stdout.read(&mut b) {
                if n == 0 || tx.send(b[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let start = Instant::now();
        loop {
            if stop.load(Ordering::Acquire) || start.elapsed() >= TIMEOUT {
                return Err(network());
            }
            match rx.recv_timeout(TICK) {
                Ok(bytes) => feed(&bytes)?,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    if let Some(status) = child.try_wait().map_err(|_| failed())? {
                        return status.success().then_some(()).ok_or(failed());
                    }
                    std::thread::sleep(TICK);
                }
            }
        }
    })();
    let _ = std::fs::remove_dir(&dir);
    result
}

#[test]
fn chunks() {
    for line in [
        r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"text":"Việt"}}}"#,
        r#"{"type":"item.completed","item":{"type":"agent_message","text":"Việt"}}"#,
        r#"data: {"type":"content_block_delta","delta":{"text":"Việt"}}"#,
        r#"data: {"choices":[{"delta":{"content":"Việt"}}]}"#,
    ] {
        let data = format!("{line}\r\n");
        for i in 0..data.len() {
            let mut d = Decoder::default();
            let mut answer = String::new();
            for b in [&data.as_bytes()[..i], &data.as_bytes()[i..]] {
                d.feed(b, &mut |t| answer.push_str(t)).unwrap();
            }
            assert_eq!(answer, "Việt");
        }
    }
}

#[test]
#[ignore = "Gửi một câu ngắn cho mỗi CLI đã đăng nhập"]
fn live_pair() {
    let mut results = vec![];
    for source in [Provider::ClaudeCode, Provider::Codex] {
        let mut decoder = Decoder::default();
        let mut text = String::new();
        let r = cli(
            &ChatConfig { provider: source, ..Default::default() },
            &Request {
                id: 1,
                messages: vec![(true, "Reply only OK.".into())],
            },
            &AtomicBool::new(false),
            &mut |b| decoder.feed(b, &mut |s| text.push_str(s)),
        );
        results.push((source, r, text.trim() == "OK"));
    }
    assert!(
        results.iter().all(|(_, r, ok)| r.is_ok() && *ok),
        "{results:?}"
    );
}
