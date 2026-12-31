//! Optional, local-only fallback for the installed Antigravity app.
use super::*;
use crate::{dev, hooks::pipe};
use std::net::{Ipv4Addr, TcpStream};
use windows::Win32::NetworkManagement::IpHelper::{MIB_TCP_STATE_ESTAB, MIB_TCP_STATE_LISTEN};

const ENDPOINT: &str = "/exa.language_server_pb.LanguageServerService/GetUserStatus";

fn parse(body: &[u8], now: Unix) -> Option<Vec<Quota>> {
    let root: serde_json::Value = serde_json::from_slice(body).ok()?;
    let models = root
        .pointer("/userStatus/cascadeModelConfigData/clientModelConfigs")?
        .as_array()?;
    let mut groups = Vec::new();
    for model in models {
        let Some(info) = model.get("quotaInfo") else {
            continue;
        };
        let label = model.get("label")?.as_str()?.trim();
        let remaining = info.get("remainingFraction")?.as_f64()?;
        if label.is_empty() || label.len() > 128 || !(0.0..=1.0).contains(&remaining) {
            return None;
        }
        groups.push(serde_json::json!({
            "name": label,
            "buckets": [{"id": label, "remaining_fraction": remaining, "reset_time": info.get("resetTime")}]
        }));
    }
    let data = serde_json::json!({"data":{"groups":groups}});
    quota::antigravity(&data.to_string(), now).ok()
}

fn trusted(image: &Path, root: &Path, same_user: bool) -> bool {
    same_user
        && image.starts_with(root)
        && image
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| {
                let name = name.to_ascii_lowercase();
                name.starts_with("language_server") && name.ends_with(".exe")
            })
}

fn csrf(args: &str) -> Option<&str> {
    let mut words = args.split_ascii_whitespace().map(|s| s.trim_matches('"'));
    while let Some(word) = words.next() {
        let value = if word == "--csrf_token" {
            words.next()?
        } else if let Some(value) = word.strip_prefix("--csrf_token=") {
            value.trim_matches('"')
        } else {
            continue;
        };
        return (!value.is_empty()
            && value.len() <= 256
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)))
        .then_some(value);
    }
    None
}

fn installed(app: &Path) -> bool {
    ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .any(|key| {
            let Some(base) = env::var_os(key) else {
                return false;
            };
            let mut dir = PathBuf::from(base);
            if key == "LOCALAPPDATA" {
                dir.push("Programs");
            }
            dir.push("Antigravity");
            fs::canonicalize(dir).is_ok_and(|root| app == root.join("Antigravity.exe"))
        })
}

pub(super) fn read(now: Unix) -> Option<Vec<Quota>> {
    let processes = crate::process_names::list().ok()?;
    let me = pipe::user().ok()?;
    for p in processes
        .iter()
        .filter(|p| p.name.to_ascii_lowercase().starts_with("language_server"))
    {
        if !processes
            .iter()
            .any(|a| a.pid == p.parent && a.name.eq_ignore_ascii_case("Antigravity.exe"))
        {
            continue;
        }
        let Some(parent) = dev::open_proc(PROCESS_QUERY_LIMITED_INFORMATION, p.parent) else {
            continue;
        };
        let Some(child) = dev::open_proc(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, p.pid) else {
            continue;
        };
        let parent = HANDLE(parent.as_raw_handle());
        let child = HANDLE(child.as_raw_handle());
        let app = fs::canonicalize(dev::process_image(parent)?).ok()?;
        let image = fs::canonicalize(dev::process_image(child)?).ok()?;
        if !installed(&app)
            || !trusted(
                &image,
                app.parent()?,
                pipe::process_user(child).ok()? == me && pipe::process_user(parent).ok()? == me,
            )
        {
            continue;
        }
        for row in dev::local_tcp_rows()
            .into_iter()
            .filter(|r| r.dwOwningPid == p.pid && r.dwState == MIB_TCP_STATE_LISTEN.0 as u32)
            .take(3)
        {
            let port = u16::from_be(row.dwLocalPort as u16);
            let Some(stream) = connect(port, p.pid) else {
                continue;
            };
            let (args, _) = dev::read_peb(child, true)?;
            if let Some(rows) = request(stream, csrf(&args)?, now) {
                return Some(rows);
            }
        }
        return None;
    }
    None
}

fn connect(port: u16, pid: u32) -> Option<TcpStream> {
    let stream = TcpStream::connect_timeout(
        &(Ipv4Addr::LOCALHOST, port).into(),
        Duration::from_millis(200),
    )
    .ok()?;
    let client = stream.local_addr().ok()?.port();
    // Verify the connected peer, not just the earlier listener snapshot.
    dev::local_tcp_rows()
        .iter()
        .any(|r| {
            r.dwOwningPid == pid
                && r.dwState == MIB_TCP_STATE_ESTAB.0 as u32
                && r.dwRemoteAddr == r.dwLocalAddr
                && u16::from_be(r.dwLocalPort as u16) == port
                && u16::from_be(r.dwRemotePort as u16) == client
        })
        .then_some(stream)
}

fn request(mut stream: TcpStream, token: &str, now: Unix) -> Option<Vec<Quota>> {
    let peer = stream.peer_addr().ok()?;
    if peer.ip() != Ipv4Addr::LOCALHOST {
        return None;
    }
    let timeout = Duration::from_millis(650);
    stream.set_write_timeout(Some(timeout)).ok()?;
    // HTTP/1.0 close framing avoids chunked responses and never follows redirects or proxies.
    write!(stream, "POST {ENDPOINT} HTTP/1.0\r\nHost: {peer}\r\nX-Codeium-Csrf-Token: {token}\r\nConnect-Protocol-Version: 1\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").ok()?;
    let start = Instant::now();
    let mut response = Vec::new();
    let mut buf = [0; 8192];
    loop {
        stream
            .set_read_timeout(Some(timeout.checked_sub(start.elapsed())?))
            .ok()?;
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        if response.len() + n > HTTP_LIMIT {
            return None;
        }
        response.extend_from_slice(&buf[..n]);
    }
    let end = response.windows(4).position(|s| s == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&response[..end]).ok()?;
    if !matches!(head.split_whitespace().nth(1), Some("200")) {
        return None;
    }
    parse(&response[end + 4..], now)
}

#[cfg(test)]
mod tests {
    use super::*;
    const BODY: &str = r#"{"userStatus":{"cascadeModelConfigData":{"clientModelConfigs":[{"label":"Gemini Pro","quotaInfo":{"remainingFraction":0.75,"resetTime":"2025-01-01T00:00:00Z"}},{"label":"Claude","quotaInfo":{"remainingFraction":0}}]}}}"#;

    #[test]
    fn restrict_identity_and_header() {
        let root = Path::new("Antigravity");
        let image = root.join("bin/language_server_windows_x64.exe");
        assert!(trusted(&image, root, true));
        assert!(!trusted(&image, root, false));
        assert!(!trusted(
            Path::new("Antigravity-copy/language_server.exe"),
            root,
            true
        ));
        assert!(!trusted(Path::new("Antigravity/bin/other.exe"), root, true));
        assert!(csrf("--csrf_token=fake-id").is_some());
        assert!(csrf("--csrf_token bad:value").is_none());
    }

    #[test]
    fn reject_unknown_or_invalid_data() {
        for body in [
            "{}".to_string(),
            BODY.replace("0.75", "1.1"),
            BODY.replace("remainingFraction", "other"),
        ] {
            assert!(parse(body.as_bytes(), 1).is_none());
        }
    }

    fn fake(status: u16, body: &'static str) -> Option<Vec<Quota>> {
        let server = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = server.local_addr().unwrap();
        let task = thread::spawn(move || {
            let (mut s, _) = server.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut data = Vec::new();
            let mut byte = [0];
            while !data.ends_with(b"\r\n\r\n{}") && data.len() < 4096 {
                s.read_exact(&mut byte).unwrap();
                data.push(byte[0]);
            }
            let head = std::str::from_utf8(&data).unwrap();
            assert!(head.starts_with(&format!("POST {ENDPOINT} ")));
            assert!(head.contains("X-Codeium-Csrf-Token: fake\r\n"));
            write!(
                s,
                "HTTP/1.0 {status} OK\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let result = request(TcpStream::connect(addr).unwrap(), "fake", 1);
        task.join().unwrap();
        result
    }

    #[test]
    fn local_reply_uses_cli_grouping() {
        let rows = fake(200, BODY).unwrap();
        let windows = &rows[0].windows;
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].used, 25);
        assert_eq!(windows[0].resets_at, Some(1735689600));
        assert_eq!(windows[1].used, 100);
        assert!(fake(302, BODY).is_none());
    }
}
