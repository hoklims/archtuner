//! Toutes les écritures passent par la même boucle. Un lecteur peut dormir sur
//! stdin sans bloquer la détection des événements. Un seul appel métier est en
//! cours à la fois, y compris si plusieurs appels arrivent dans la même lecture.
use super::*;
use session::{Action, Session, cancellation};
use std::collections::VecDeque;
use std::io::{BufRead, Read, Write};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

pub(crate) const MAX_FRAME: usize = 256 * 1024;
const MAX_PENDING: usize = 64;
const POLL: Duration = Duration::from_millis(200);

enum Input {
    Message(Value),
    ParseError,
    End(io::Result<()>),
    Done(Result<Value, RpcError>),
}

fn frames(
    mut reader: impl BufRead,
    tx: &SyncSender<Input>,
    permits: mpsc::Receiver<()>,
) -> io::Result<()> {
    let mut line = Vec::new();
    while permits.recv().is_ok() {
        line.clear();
        let size = reader
            .by_ref()
            .take(MAX_FRAME as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if size == 0 {
            return Ok(());
        }
        let input = if size > MAX_FRAME {
            if !line.ends_with(b"\n") {
                reader.skip_until(b'\n')?;
            }
            Input::ParseError
        } else {
            serde_json::from_slice(&line).map_or(Input::ParseError, Input::Message)
        };
        if tx.send(input).is_err() {
            return Ok(());
        }
    }
    Ok(())
}
fn emit(writer: &mut impl Write, msg: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *writer, msg).map_err(io::Error::other)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

enum Queued {
    Message(Value),
    BadFrame,
}
struct Active {
    id: Value,
    cancelled: bool,
}

pub(crate) fn run(
    backend: Arc<dyn Backend>,
    reader: impl BufRead + Send + 'static,
    mut writer: impl Write,
) -> io::Result<()> {
    let (sender, inbox) = mpsc::sync_channel(16);
    // Ralentir uniquement le lecteur quand la file est pleine. Le travailleur
    // peut toujours poster sa réponse et la boucle libérer la file.
    let (release, permits) = mpsc::sync_channel(MAX_PENDING);
    for _ in 0..MAX_PENDING {
        let _ = release.try_send(());
    }
    let (submit, work) = mpsc::sync_channel::<Call>(1);
    let results = sender.clone();
    let service = Arc::clone(&backend);
    thread::Builder::new()
        .name("mcp-service".into())
        .spawn(move || {
            while let Ok(call) = work.recv() {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    call.execute(&*service)
                }))
                .unwrap_or_else(|_| Err(internal()));
                if results.send(Input::Done(result)).is_err() {
                    break;
                }
            }
        })?;
    thread::Builder::new()
        .name("mcp-reader".into())
        .spawn(move || {
            let end = frames(reader, &sender, permits);
            let _ = sender.send(Input::End(end));
        })?;

    let mut session = Session::default();
    let mut active: Option<Active> = None;
    let mut pending = VecDeque::new();
    let mut eof = false;
    let mut tick = Instant::now() + POLL;
    loop {
        if active.is_none() {
            if let Some(frame) = pending.pop_front() {
                let _ = release.try_send(());
                let action = match frame {
                    Queued::Message(msg) => session.incoming(msg, &*backend),
                    Queued::BadFrame => {
                        Action::Write(failure(Value::Null, rpc(-32700, "Parse error")))
                    }
                };
                match action {
                    Action::Write(msg) => emit(&mut writer, &msg)?,
                    Action::Run(id, call) => {
                        submit
                            .send(call)
                            .map_err(|_| io::Error::other("MCP worker stopped"))?;
                        active = Some(Active {
                            id,
                            cancelled: false,
                        });
                    }
                    Action::None => {}
                }
                continue;
            }
            if eof {
                for msg in session.finish() {
                    emit(&mut writer, &msg)?;
                }
                return Ok(());
            }
        }
        let now = Instant::now();
        if now >= tick {
            if session.watching() {
                for msg in session.updates(backend.latest()) {
                    emit(&mut writer, &msg)?;
                }
            }
            tick = Instant::now() + POLL;
        }
        match inbox.recv_timeout(tick.saturating_duration_since(Instant::now())) {
            Ok(Input::Message(msg)) => {
                if let Some(id) = cancellation(&msg) {
                    let _ = release.try_send(());
                    session.cancel(id);
                    if let Some(job) = &mut active
                        && job.id == *id
                    {
                        job.cancelled = true;
                    }
                    pending.retain(|entry| {
                        if matches!(entry,Queued::Message(v) if v.get("id")==Some(id)) {
                            let _ = release.try_send(());
                            false
                        } else {
                            true
                        }
                    });
                } else {
                    pending.push_back(Queued::Message(msg));
                }
            }
            Ok(Input::ParseError) => pending.push_back(Queued::BadFrame),
            Ok(Input::End(status)) => {
                status?;
                eof = true;
            }
            Ok(Input::Done(result)) => {
                let job = active
                    .take()
                    .ok_or_else(|| io::Error::other("MCP unexpected reply"))?;
                if !job.cancelled {
                    emit(&mut writer, &response(job.id, session.modern(), result))?;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other("MCP reader stopped"));
            }
        }
    }
}
