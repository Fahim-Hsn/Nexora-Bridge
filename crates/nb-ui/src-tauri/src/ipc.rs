//! The client side of docs/IPC.md: one connection to the daemon, kept open and reopened.
//!
//! A thread connects, reads lines and hands answers to their callers; notifications go to
//! the window as the `ipc://notify` event. `ipc://connection` says when the daemon comes and
//! goes. Calls write their line and wait for the answer with the same id.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{GenericFilePath, GenericNamespaced, Stream};
use serde_json::{json, Value};

/// How long a call waits for its answer. diag.run answers at once and streams the rest.
const ANSWER: Duration = Duration::from_secs(10);
/// How often to look for the daemon while it is away.
const RETRY: Duration = Duration::from_secs(1);

/// The code the window shows as "the daemon is not running".
const NOT_RUNNING: i64 = -1;

type Answer = Result<Value, Value>;

pub struct Ipc {
    writer: Mutex<Option<Shared>>,
    pending: Mutex<HashMap<u64, Sender<Answer>>>,
    next: AtomicU64,
    up: AtomicBool,
}

impl Ipc {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            writer: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            up: AtomicBool::new(false),
        })
    }

    pub fn connected(&self) -> bool {
        self.up.load(Ordering::Relaxed)
    }

    /// Keep a connection on a thread of its own. `notify(method, params)` gets every
    /// notification, `connection(up)` every change. `missing()` runs once if there is no daemon
    /// at the start.
    pub fn run(
        self: &Arc<Self>,
        notify: impl Fn(&str, Value) + Send + 'static,
        connection: impl Fn(bool) + Send + 'static,
        missing: impl FnOnce() + Send + 'static,
    ) {
        let ipc = self.clone();
        let mut missing = Some(missing);
        std::thread::Builder::new()
            .name("ipc".into())
            .spawn(move || loop {
                let stream = endpoint().and_then(|e| connect(&e).ok());
                let missing = missing.take();
                let Some(stream) = stream else {
                    if let Some(missing) = missing {
                        missing();
                    }
                    std::thread::sleep(RETRY);
                    continue;
                };
                let stream = Shared(Arc::new(stream));
                *ipc.writer.lock().unwrap() = Some(stream.clone());
                ipc.up.store(true, Ordering::Relaxed);
                connection(true);
                ipc.read(BufReader::new(stream), &notify);
                *ipc.writer.lock().unwrap() = None;
                ipc.up.store(false, Ordering::Relaxed);
                for (_, waiting) in ipc.pending.lock().unwrap().drain() {
                    let _ = waiting.send(Err(not_running()));
                }
                connection(false);
                std::thread::sleep(RETRY);
            })
            .expect("could not start the IPC thread");
    }

    fn read(&self, mut reader: impl BufRead, notify: &impl Fn(&str, Value)) {
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            let Ok(mut message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if let Some(id) = message.get("id").and_then(Value::as_u64) {
                let answer = match message.get_mut("error") {
                    Some(error) => Err(error.take()),
                    None => Ok(message
                        .get_mut("result")
                        .map(Value::take)
                        .unwrap_or(Value::Null)),
                };
                if let Some(waiting) = self.pending.lock().unwrap().remove(&id) {
                    let _ = waiting.send(answer);
                }
            } else if let Some(method) = message.get("method").and_then(Value::as_str) {
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                notify(method, params);
            }
        }
    }

    /// One request and its answer: the `result`, or the `error` object as the daemon sent it.
    /// Blocks; call it off the main thread.
    pub fn call(&self, method: &str, params: Value) -> Answer {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut request = json!({"jsonrpc": "2.0", "id": id, "method": method});
        if !params.is_null() {
            request["params"] = params;
        }
        let mut line = request.to_string();
        line.push('\n');

        let (send, answer) = channel();
        self.pending.lock().unwrap().insert(id, send);
        let written = match self.writer.lock().unwrap().as_mut() {
            Some(writer) => writer.write_all(line.as_bytes()).is_ok(),
            None => false,
        };
        if !written {
            self.pending.lock().unwrap().remove(&id);
            return Err(not_running());
        }
        match answer.recv_timeout(ANSWER) {
            Ok(answer) => answer,
            Err(RecvTimeoutError::Timeout) => {
                self.pending.lock().unwrap().remove(&id);
                Err(json!({"code": NOT_RUNNING, "message": "the daemon did not answer"}))
            }
            Err(RecvTimeoutError::Disconnected) => Err(not_running()),
        }
    }
}

fn not_running() -> Value {
    json!({"code": NOT_RUNNING, "message": "the daemon is not running"})
}

/// Where the daemon listens (docs/IPC.md): the pipe name on Windows, the socket path elsewhere.
fn endpoint() -> Option<String> {
    if cfg!(windows) {
        return Some("nexora-bridge".into());
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let base = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        home.join(".config")
    };
    Some(
        base.join("NexoraBridge/nb.sock")
            .to_string_lossy()
            .into_owned(),
    )
}

fn connect(endpoint: &str) -> io::Result<Stream> {
    let name = if cfg!(windows) {
        endpoint.to_ns_name::<GenericNamespaced>()?
    } else {
        endpoint.to_fs_name::<GenericFilePath>()?
    };
    Stream::connect(name)
}

/// One stream, read on one thread and written on others: `&Stream` does both.
#[derive(Clone)]
struct Shared(Arc<Stream>);

impl Read for Shared {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl Write for Shared {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.0).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&*self.0).flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_without_a_daemon_says_so() {
        let ipc = Ipc::new();
        let error = ipc.call("status.get", Value::Null).unwrap_err();
        assert_eq!(error["code"], NOT_RUNNING);
    }

    #[test]
    fn answers_reach_their_caller_and_notifications_the_window() {
        let ipc = Ipc::new();
        let (send, answer) = channel();
        ipc.pending.lock().unwrap().insert(7, send);
        let seen = Mutex::new(Vec::new());
        let lines = concat!(
            r#"{"jsonrpc":"2.0","method":"rtt","params":{"t_ms":1,"rtt_us":2400}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":7,"result":{"mode":"link"}}"#,
            "\n",
            "not json\n",
        );
        ipc.read(lines.as_bytes(), &|method: &str, params| {
            seen.lock().unwrap().push((method.to_string(), params))
        });
        assert_eq!(answer.recv().unwrap().unwrap()["mode"], "link");
        let seen = seen.into_inner().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, "rtt");
        assert_eq!(seen[0].1["rtt_us"], 2400);
    }

    #[test]
    fn an_error_answer_keeps_its_code() {
        let ipc = Ipc::new();
        let (send, answer) = channel();
        ipc.pending.lock().unwrap().insert(3, send);
        let line = r#"{"jsonrpc":"2.0","id":3,"error":{"code":8,"message":"unsupported"}}"#;
        ipc.read(line.as_bytes(), &|_: &str, _| {});
        assert_eq!(answer.recv().unwrap().unwrap_err()["code"], 8);
    }
}
