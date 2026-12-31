//! Workspaces of the GlazeWM window manager, read from its WebSocket server on this PC.
//!
//! One thread waits on the socket. GlazeWM pushes an event when something changes, and the workspaces are read again.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpStream};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use crate::worker::Worker;
use pilune_core::data::{WindowId, Workspace};
use pilune_core::msg::{Emit, Event};
use serde_json::Value;
use base64::{Engine, engine::general_purpose::STANDARD};
use windows::Win32::Security::Cryptography::{
    BCRYPT_SHA1_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, BCryptHash,
};

const PORT: u16 = 6123;
const HANDSHAKE: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 2_000 });
/// GlazeWM is not running: how long until the next look.
const RETRY: Duration = Duration::from_secs(5);
const MESSAGE_LIMIT: usize = 16 * 1024 * 1024;

const QUERY: &str = "query workspaces";
const SUBSCRIBE: &str = "sub --events focus_changed focused_container_moved monitor_added monitor_updated monitor_removed \
    user_config_changed window_managed window_unmanaged workspace_activated workspace_deactivated workspace_updated";

const TEXT: u8 = 1;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

#[derive(Default)]
struct State {
    stopped: bool,
    /// Only used to interrupt a blocking read or write at shutdown.
    cancel: Option<TcpStream>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    /// Nothing is sent once the source is dropped, so an old answer cannot undo the switch in Settings.
    fn emit(&self, emit: &Emit, list: Option<Vec<Workspace>>) {
        let st = self.state.lock().unwrap();
        if !st.stopped {
            emit(Event::Workspaces(list));
        }
    }
}

pub struct Glaze(Arc<Shared>, Worker);

impl Glaze {
    pub fn start(worker: &Worker, emit: Emit) -> Self {
        Self::on_port(worker, PORT, emit)
    }

    fn on_port(worker: &Worker, port: u16, emit: Emit) -> Self {
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        let spawned = thread::Builder::new().name("glazewm".into()).spawn(move || run(&s, port, &emit));
        drop(spawned);
        Self(shared, worker.clone())
    }
}

impl Drop for Glaze {
    fn drop(&mut self) {
        let mut st = self.0.state.lock().unwrap();
        st.stopped = true;
        if let Some(socket) = st.cancel.take() {
            // Even cancellation runs off the UI thread. No wait for the peer or connection worker.
            self.1.run(move || { let _ = socket.shutdown(Shutdown::Both); });
        }
        self.0.wake.notify_all();
    }
}

fn run(s: &Shared, port: u16, emit: &Emit) {
    loop {
        if let Ok(reader) = connect(s, port) {
            let _ = listen(s, reader, emit);
            s.emit(emit, None);
        }
        let mut st = s.state.lock().unwrap();
        st.cancel = None;
        let (st, _) = s.wake.wait_timeout_while(st, RETRY, |st| !st.stopped).unwrap();
        if st.stopped {
            return;
        }
    }
}

fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    // SAFETY: The system generator writes only to this local buffer.
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
        .ok().map_err(io::Error::other)?;
    Ok(bytes)
}

fn accept_key(key: &str) -> io::Result<String> {
    let input = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let mut digest = [0; 20];
    // SAFETY: Both slices live through the call. RFC 6455 specifies SHA-1 for the upgrade response.
    unsafe { BCryptHash(BCRYPT_SHA1_ALG_HANDLE, None, input.as_bytes(), &mut digest) }
        .ok().map_err(io::Error::other)?;
    Ok(STANDARD.encode(digest))
}

fn connect(s: &Shared, port: u16) -> io::Result<BufReader<TcpStream>> {
    // Not `connect_timeout`: Windows then sometimes takes the copy in `cancel` for unconnected and shutting it down fails.
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    {
        let mut st = s.state.lock().unwrap();
        if st.stopped {
            return Err(io::ErrorKind::Interrupted.into());
        }
        st.cancel = Some(stream.try_clone()?);
    }
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(HANDSHAKE))?;
    stream.set_write_timeout(Some(HANDSHAKE))?;
    let key = STANDARD.encode(random::<16>()?);
    let expected = accept_key(&key)?;
    write!(
        stream,
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    )?;
    let mut reader = BufReader::new(stream);
    let mut head = (&mut reader).take(16 * 1024);
    let mut line = String::new();
    head.read_line(&mut line)?;
    if line.split(' ').nth(1) != Some("101") {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let (mut upgrade, mut connection, mut accepted) = (false, false, false);
    while line != "\r\n" {
        line.clear();
        if head.read_line(&mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if let Some((name, value)) = line.split_once(':') {
            let value = value.trim();
            if name.eq_ignore_ascii_case("Upgrade") {
                upgrade = value.eq_ignore_ascii_case("websocket");
            } else if name.eq_ignore_ascii_case("Connection") {
                connection = value.split(',').any(|v| v.trim().eq_ignore_ascii_case("upgrade"));
            } else if name.eq_ignore_ascii_case("Sec-WebSocket-Accept") {
                accepted = value == expected;
            }
        }
    }
    if !(upgrade && connection && accepted) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // Windows keeps the timeout per handle, so it has to be cleared on the one that reads.
    reader.get_ref().set_read_timeout(None)?;
    Ok(reader)
}

fn listen(s: &Shared, mut reader: BufReader<TcpStream>, emit: &Emit) -> io::Result<()> {
    let mut writer = reader.get_ref().try_clone()?;
    let mut send = |opcode, payload: &[u8]| writer.write_all(&frame(opcode, payload)?);
    send(TEXT, SUBSCRIBE.as_bytes())?;
    send(TEXT, QUERY.as_bytes())?;
    // A burst of events needs one more read, not one each.
    let (mut asked, mut again) = (true, false);
    let mut last = None;
    loop {
        let text = message(&mut send, &mut reader)?;
        let Ok(v) = serde_json::from_slice::<Value>(&text) else { continue };
        if v["messageType"] == "event_subscription" {
            if asked {
                again = true;
            } else {
                send(TEXT, QUERY.as_bytes())?;
                asked = true;
            }
        } else if v["clientMessage"] == QUERY {
            asked = std::mem::take(&mut again);
            if asked {
                send(TEXT, QUERY.as_bytes())?;
            }
            let list = workspaces(&v);
            if list.is_some() && list != last {
                last.clone_from(&list);
                s.emit(emit, list);
            }
        }
    }
}

fn workspaces(answer: &Value) -> Option<Vec<Workspace>> {
    let list = answer["data"]["workspaces"].as_array()?;
    if list.len() > 128 {
        return None;
    }
    Some(
        list.iter()
            .filter_map(|w| {
                let name = w["name"].as_str()?.to_owned();
                let label = w["displayName"].as_str().filter(|s| !s.is_empty()).unwrap_or(&name).to_owned();
                let mut windows = vec![];
                collect(w, &mut windows);
                let flag = |key: &str| w[key].as_bool().unwrap_or(false);
                Some(Workspace { monitor: None, axis: None, name, label, focused: flag("hasFocus"), shown: flag("isDisplayed"), windows })
            })
            .collect(),
    )
}

/// Windows sit in the workspace or in nested split containers.
fn collect(node: &Value, out: &mut Vec<WindowId>) {
    for child in node["children"].as_array().into_iter().flatten() {
        if let Some(id) = child["handle"].as_i64() {
            out.push(id as WindowId);
        }
        collect(child, out);
    }
}

fn frame(opcode: u8, payload: &[u8]) -> io::Result<Vec<u8>> {
    let mask = random::<4>()?;
    let mut out = vec![0x80 | opcode];
    match payload.len() {
        n @ 0..=125 => out.push(0x80 | n as u8),
        n @ 126..=0xffff => {
            out.push(0x80 | 126);
            out.extend((n as u16).to_be_bytes());
        }
        n => {
            out.push(0x80 | 127);
            out.extend((n as u64).to_be_bytes());
        }
    }
    out.extend(mask);
    out.extend(payload.iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m));
    Ok(out)
}

/// The next whole text message. Answers pings on the way.
fn message(send: &mut impl FnMut(u8, &[u8]) -> io::Result<()>, r: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut whole = vec![];
    loop {
        let mut head = [0u8; 2];
        r.read_exact(&mut head)?;
        let len = match head[1] & 0x7f {
            126 => {
                let mut b = [0u8; 2];
                r.read_exact(&mut b)?;
                u64::from(u16::from_be_bytes(b))
            }
            127 => {
                let mut b = [0u8; 8];
                r.read_exact(&mut b)?;
                u64::from_be_bytes(b)
            }
            n => u64::from(n),
        };
        // A server never masks.
        if head[1] & 0x80 != 0 || len > (MESSAGE_LIMIT - whole.len()) as u64 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut part = vec![0; len as usize];
        r.read_exact(&mut part)?;
        match head[0] & 0x0f {
            CLOSE => return Err(io::ErrorKind::ConnectionAborted.into()),
            PING => send(PONG, &part)?,
            PONG => {}
            _ => {
                whole.append(&mut part);
                if head[0] & 0x80 != 0 {
                    return Ok(whole);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc;

    const WAIT: Duration = Duration::from_secs(5);

    /// What a server sends: no mask.
    fn plain(first: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![first];
        if payload.len() < 126 {
            out.push(payload.len() as u8);
        } else {
            out.push(126);
            out.extend((payload.len() as u16).to_be_bytes());
        }
        out.extend(payload);
        out
    }

    fn read_client(r: &mut impl Read) -> (u8, String) {
        let mut head = [0u8; 2];
        r.read_exact(&mut head).unwrap();
        assert_ne!(head[1] & 0x80, 0, "a client frame must be masked");
        let mut len = usize::from(head[1] & 0x7f);
        if len == 126 {
            let mut b = [0u8; 2];
            r.read_exact(&mut b).unwrap();
            len = usize::from(u16::from_be_bytes(b));
        }
        let mut mask = [0u8; 4];
        r.read_exact(&mut mask).unwrap();
        let mut body = vec![0; len];
        r.read_exact(&mut body).unwrap();
        body.iter_mut().zip(mask.iter().cycle()).for_each(|(b, m)| *b ^= m);
        (head[0] & 0x0f, String::from_utf8(body).unwrap())
    }

    fn accept(listener: &TcpListener) -> BufReader<TcpStream> {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut r = BufReader::new(stream);
        let mut line = String::new();
        let mut key = None;
        while line != "\r\n" {
            line.clear();
            assert_ne!(r.read_line(&mut line).unwrap(), 0);
            if let Some(value) = line.strip_prefix("Sec-WebSocket-Key: ") {
                key = Some(accept_key(value.trim()).unwrap());
            }
        }
        write!(r.get_mut(), "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", key.unwrap()).unwrap();
        r
    }

    fn answer(focused: &str) -> Vec<u8> {
        let one = |name: &str, children: Value| {
            serde_json::json!({
                "type": "workspace", "name": name, "displayName": null, "children": children,
                "hasFocus": name == focused, "isDisplayed": name == focused,
            })
        };
        let split = serde_json::json!([
            { "type": "window", "handle": 11, "title": "Editor" },
            { "type": "split", "children": [{ "type": "window", "handle": 12 }, { "type": "window", "handle": 13 }] },
        ]);
        let list = [one("1", split), one("2", serde_json::json!([]))];
        serde_json::json!({
            "messageType": "client_response", "clientMessage": QUERY, "success": true, "error": null,
            "data": { "workspaces": list },
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn reads_workspaces_follows_events_and_reports_the_end() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let (tx, rx) = mpsc::channel();
        let _glaze = Glaze::on_port(
            &Worker::start(),
            listener.local_addr().unwrap().port(),
            Arc::new(move |e| {
                if let Event::Workspaces(list) = e {
                    let _ = tx.send(list);
                }
            }),
        );
        let mut server = accept(&listener);
        assert!(read_client(&mut server).1.starts_with("sub --events "));
        assert_eq!(read_client(&mut server), (TEXT, QUERY.into()));

        // One message in two frames, with a ping between them.
        let full = answer("1");
        let (a, b) = full.split_at(100);
        for part in [plain(TEXT, a), plain(0x80 | PING, b"hi"), plain(0x80, b)] {
            server.get_mut().write_all(&part).unwrap();
        }
        assert_eq!(read_client(&mut server), (PONG, "hi".into()));
        let list = rx.recv_timeout(WAIT).unwrap().unwrap();
        assert_eq!(list[0].windows, [11, 12, 13], "windows in nested splits count too");
        assert!(list[0].focused && list[0].shown && list[0].label == "1");
        assert!(!list[1].focused && list[1].windows.is_empty());

        // A quiet spell longer than the handshake limit must not end the connection.
        thread::sleep(HANDSHAKE * 2);
        assert!(rx.try_recv().is_err());

        // Two events in a row: one read now, one more after its answer. The same answer again is not sent on.
        let event = plain(0x80 | TEXT, br#"{"messageType":"event_subscription","data":{"eventType":"focus_changed"}}"#);
        server.get_mut().write_all(&[event.clone(), event].concat()).unwrap();
        for focused in ["2", "2"] {
            assert_eq!(read_client(&mut server), (TEXT, QUERY.into()));
            server.get_mut().write_all(&plain(0x80 | TEXT, &answer(focused))).unwrap();
        }
        assert!(rx.recv_timeout(WAIT).unwrap().unwrap()[1].focused);

        drop(server);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), None, "GlazeWM closed");
    }

    #[test]
    fn disabling_while_the_peer_stalls_during_upgrade_ends_the_worker() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let (tx, rx) = mpsc::channel();
        let glaze = Glaze::on_port(&Worker::start(), listener.local_addr().unwrap().port(), Arc::new(move |_| tx.send(()).unwrap()));
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut r = BufReader::new(stream);
        let mut line = String::new();
        while line != "\r\n" {
            line.clear();
            assert_ne!(r.read_line(&mut line).unwrap(), 0);
        }
        drop(glaze);
        assert_eq!(rx.recv_timeout(WAIT), Err(mpsc::RecvTimeoutError::Disconnected));
    }

    #[test]
    fn dropping_it_ends_the_connection_and_says_nothing_more() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let (tx, rx) = mpsc::channel();
        let glaze = Glaze::on_port(&Worker::start(), listener.local_addr().unwrap().port(), Arc::new(move |_| tx.send(()).unwrap()));
        let mut server = accept(&listener);
        read_client(&mut server);
        read_client(&mut server);
        drop(glaze);
        assert_eq!(server.read(&mut [0; 8]).unwrap(), 0, "the server is told right away");
        drop(server);
        // The sender lives in the thread, so this ends only when the thread does.
        assert_eq!(rx.recv_timeout(WAIT), Err(mpsc::RecvTimeoutError::Disconnected));
    }

    #[test]
    fn a_bare_switching_protocols_reply_is_not_a_websocket() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.write_all(b"HTTP/1.1 101 Switching Protocols\r\n\r\n").unwrap();
            let mut data = [0; 1024];
            s.set_read_timeout(Some(WAIT)).unwrap();
            let _ = s.read(&mut data);
        });
        assert!(connect(&Shared::default(), port).is_err());
        server.join().unwrap();
    }

    #[test]
    fn masks_change_for_each_frame() {
        assert_ne!(frame(TEXT, b"query").unwrap(), frame(TEXT, b"query").unwrap());
    }

    #[test]
    fn another_program_on_the_port_is_left_alone() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.write_all(b"HTTP/1.1 404 Not Found\r\n\r\n").unwrap();
        });
        assert!(connect(&Shared::default(), port).is_err());
        server.join().unwrap();
    }

}
