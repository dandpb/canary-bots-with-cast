use super::OperatorServer;
use crate::monitor::validate_cast_endpoint;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Weak, atomic::Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;

pub(super) const MAX_CONNECTIONS: usize = 16;
const MAX_HEADER: usize = 8192;
const MAX_BODY: usize = 4096;
const READ: Duration = Duration::from_secs(3);
const REQUEST: Duration = Duration::from_secs(50);

pub(super) type Result<T> = std::result::Result<T, Response>;
pub(super) struct Response {
    status: u16,
    mime: &'static str,
    payload: Cow<'static, [u8]>,
}

impl Response {
    pub(super) fn bytes(
        status: u16,
        mime: &'static str,
        payload: impl Into<Cow<'static, [u8]>>,
    ) -> Self {
        Self {
            status,
            mime,
            payload: payload.into(),
        }
    }
    pub(super) fn json(value: Value) -> Self {
        Self::bytes(200, "application/json", value.to_string().into_bytes())
    }
    pub(super) fn error(status: u16, message: &str) -> Self {
        Self::bytes(
            status,
            "application/json",
            json!({"error":message}).to_string().into_bytes(),
        )
    }
    pub(super) fn invalid() -> Self {
        Self::error(400, "Requisição inválida.")
    }
    pub(super) fn internal() -> Self {
        Self::error(500, "O painel não concluiu a solicitação.")
    }

    fn send(&self, mut stream: &TcpStream, deadline: Instant) -> io::Result<()> {
        let charset = if self.mime.starts_with("text/") || self.mime == "application/json" {
            "; charset=utf-8"
        } else {
            ""
        };
        let header = format!(
            "HTTP/1.1 {} Response\r\nContent-Type: {}{charset}\r\nContent-Length: {}\r\n\
             Connection: close\r\nCache-Control: no-store\r\n\
             X-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\n\
             Referrer-Policy: no-referrer\r\n\
             Content-Security-Policy: default-src 'self'; img-src 'self' blob:; style-src 'self'; script-src 'self'; \
             connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'\r\n\r\n",
            self.status,
            self.mime,
            self.payload.len()
        );
        for mut bytes in [header.as_bytes(), self.payload.as_ref()] {
            while !bytes.is_empty() {
                stream.set_write_timeout(Some(remaining(deadline)?))?;
                let count = stream.write(bytes)?;
                if count == 0 {
                    return Err(io::ErrorKind::WriteZero.into());
                }
                bytes = &bytes[count..];
            }
        }
        Ok(())
    }
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or(io::ErrorKind::TimedOut.into())
}

fn read(mut stream: &TcpStream, buffer: &mut [u8], deadline: Instant) -> io::Result<usize> {
    stream.set_read_timeout(Some(remaining(deadline)?))?;
    let n = stream.read(buffer)?;
    if n == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(n)
}

impl OperatorServer {
    fn request(&self, stream: &TcpStream, deadline: Instant) -> Result<Response> {
        let mut buffer = [0; MAX_HEADER];
        let mut n: usize = 0;
        let end = Instant::now() + READ;
        let header_len = loop {
            let start = n.saturating_sub(3);
            n += read(stream, &mut buffer[n..], end).map_err(|_| Response::invalid())?;
            if let Some(pos) = buffer[start..n].windows(4).position(|p| p == b"\r\n\r\n") {
                break start + pos + 4;
            }
            if n == MAX_HEADER {
                return Err(Response::invalid());
            }
        };
        if !buffer[..header_len].is_ascii() {
            return Err(Response::invalid());
        }
        let mut storage = [httparse::EMPTY_HEADER; 128];
        let mut req = httparse::Request::new(&mut storage);
        if req.parse(&buffer[..header_len]) != Ok(httparse::Status::Complete(header_len))
            || req.version != Some(1)
        {
            return Err(Response::invalid());
        }
        let mut headers = HashMap::new();
        for header in req.headers.iter() {
            let value = std::str::from_utf8(header.value).map_err(|_| Response::invalid())?;
            if headers
                .insert(header.name.to_ascii_lowercase(), value)
                .is_some()
            {
                return Err(Response::invalid());
            }
        }
        let field = |name: &str| headers.get(name).copied().unwrap_or_default();
        let local = |value: &str| {
            value == format!("localhost:{}", self.port)
                || value == format!("127.0.0.1:{}", self.port)
        };
        if !local(field("host")) {
            return Err(Response::error(403, "Use o endereço local do painel."));
        }
        if headers.contains_key("transfer-encoding") {
            return Err(Response::invalid());
        }
        let path = req.path.ok_or_else(Response::invalid)?;
        if req.method == Some("GET") {
            return self.get(path, deadline);
        }
        if req.method != Some("POST") || path != "/api/command" || self.control.is_none() {
            return Err(Response::error(405, "Método não permitido."));
        }
        if !field("origin").strip_prefix("http://").is_some_and(local)
            || !bool::from(
                field("x-operator-token")
                    .as_bytes()
                    .ct_eq(self.token.as_bytes()),
            )
        {
            return Err(Response::error(403, "Atualize o painel e tente novamente."));
        }
        let len = field("content-length")
            .parse::<usize>()
            .map_err(|_| Response::invalid())?;
        if !(1..=MAX_BODY).contains(&len)
            || field("content-type").split(';').next() != Some("application/json")
        {
            return Err(Response::invalid());
        }
        let mut body = [0; MAX_BODY];
        let mut received = (n - header_len).min(len);
        body[..received].copy_from_slice(&buffer[header_len..header_len + received]);
        let end = Instant::now() + READ;
        while received < len {
            received +=
                read(stream, &mut body[received..len], end).map_err(|_| Response::invalid())?;
        }
        self.command(
            serde_json::from_slice(&body[..len]).map_err(|_| Response::invalid())?,
            deadline,
        )
    }

    pub fn start(mut self, host: &str) -> std::result::Result<OperatorServerHandle, String> {
        if !matches!(host, "127.0.0.1" | "0.0.0.0") {
            return Err("invalid operator host".into());
        }
        if let Some(endpoint) = &self.cast_endpoint {
            validate_cast_endpoint(endpoint)?;
        }
        let listener = TcpListener::bind((host, self.port)).map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        self.port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let server = Arc::new(self);
        let running = Arc::clone(&server);
        let listener = thread::Builder::new()
            .name("operator".into())
            .spawn(move || running.serve(listener))
            .map_err(|e| e.to_string())?;
        Ok(OperatorServerHandle {
            port: server.port,
            server,
            listener: Some(listener),
        })
    }

    fn serve(self: Arc<Self>, listener: TcpListener) -> io::Result<()> {
        let sampler = self.monitor.as_ref().map(|monitor| {
            let server = Arc::clone(&self);
            let monitor = Arc::clone(monitor);
            thread::spawn(move || {
                while !server.stop.load(Ordering::Acquire) {
                    // A transient snapshot failure must not stop future samples.
                    let _ = monitor.sample();
                    thread::park_timeout(Duration::from_secs(5));
                }
            })
        });
        let mut clients: Vec<(Weak<TcpStream>, JoinHandle<()>)> = Vec::new();
        let result = loop {
            if self.stop.load(Ordering::Acquire) {
                break Ok(());
            }
            let (stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::park_timeout(Duration::from_millis(10));
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => break Err(e),
            };
            clients.retain(|(_, t)| !t.is_finished());
            if clients.len() >= MAX_CONNECTIONS {
                let _ = Response::error(429, "Muitas conexões; tente novamente.")
                    .send(&stream, Instant::now() + Duration::from_millis(100));
                continue;
            }
            let server = Arc::clone(&self);
            let stream = Arc::new(stream);
            let socket = Arc::downgrade(&stream);
            if let Ok(task) = thread::Builder::new()
                .name("operator-request".into())
                .spawn(move || {
                    let deadline = Instant::now() + REQUEST;
                    let response = server.request(&stream, deadline).unwrap_or_else(|e| e);
                    let _ = response.send(&stream, deadline);
                })
            {
                clients.push((socket, task));
            }
        };
        drop(listener);
        self.stop.store(true, Ordering::Release);
        // Wake stalled header/body reads and large asset writes before joining.
        for (socket, _) in &clients {
            if let Some(stream) = socket.upgrade() {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
        if let Some(task) = sampler {
            task.thread().unpark();
            let _ = task.join();
        }
        for (_, task) in clients {
            let _ = task.join();
        }
        result
    }
}

pub struct OperatorServerHandle {
    pub port: u16,
    server: Arc<OperatorServer>,
    listener: Option<JoinHandle<io::Result<()>>>,
}

impl OperatorServerHandle {
    pub fn wait(mut self) -> std::result::Result<(), String> {
        self.finish(false)
    }
    pub fn close(mut self) -> std::result::Result<(), String> {
        self.finish(true)
    }
    fn finish(&mut self, stop: bool) -> std::result::Result<(), String> {
        if let Some(task) = self.listener.take() {
            if stop {
                self.server.stop.store(true, Ordering::Release);
                task.thread().unpark();
            }
            task.join()
                .map_err(|_| "operator stopped")?
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

impl Drop for OperatorServerHandle {
    fn drop(&mut self) {
        let _ = self.finish(true);
    }
}
