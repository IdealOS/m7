//! `chat` and `chat_status`: answering people with the language model ([`crate::llm`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use bus_client::{Client, Incoming, Requests};
use protocol::BusError;
use protocol::model::{
    ChatDone, ChatParams, ChatPart, ChatStatus, DEFAULT_ANSWER_TOKENS, Finish, MAX_ANSWER_TOKENS,
    MAX_CHAT_CHARS, MAX_CHAT_MESSAGES, code, method,
};
use serde_json::Value;

use crate::llm::{self, Engine, Said, WorkerSpec};

/// How often it looks for a model that has been idle long enough to let go.
const IDLE_CHECK: Duration = Duration::from_secs(30);

fn error(code: &str, message: impl Into<String>) -> BusError {
    BusError { code: code.into(), message: message.into() }
}

/// The language model, loaded or not, and who's using it.
pub struct Chat {
    spec: Option<WorkerSpec>,
    engine: tokio::sync::Mutex<Option<Engine>>,
    used: Cell<Instant>,
}

impl Chat {
    pub fn new(spec: Option<WorkerSpec>) -> Chat {
        Chat { spec, engine: tokio::sync::Mutex::new(None), used: Cell::new(Instant::now()) }
    }

    fn model(&self) -> Option<std::path::PathBuf> {
        llm::find_model(&self.spec.as_ref()?.models)
    }

    pub fn status(&self) -> ChatStatus {
        ChatStatus {
            model: self.model().and_then(|m| Some(m.file_name()?.to_string_lossy().into_owned())),
            // Busy means loaded (or loading).
            loaded: self.engine.try_lock().map(|e| e.is_some()).unwrap_or(true),
        }
    }

    /// Let the model go if nobody has asked anything for [`llm::IDLE`].
    fn let_go_if_idle(&self) {
        if let Ok(mut engine) = self.engine.try_lock()
            && engine.is_some()
            && self.used.get().elapsed() >= llm::IDLE
        {
            log::info!(
                "modeld: letting the language model go after {} idle minutes",
                llm::IDLE.as_secs() / 60
            );
            *engine = None;
        }
    }

    /// Answer a `chat` request: stream its parts to `id`, and return its end.
    pub async fn answer(&self, bus: &Client, id: u64, params: Value) -> Result<Value, BusError> {
        let start = Instant::now();
        let p: ChatParams = serde_json::from_value(params)
            .map_err(|e| error(protocol::bus::code::BAD_REQUEST, e.to_string()))?;
        if p.messages.len() > MAX_CHAT_MESSAGES
            || p.messages.iter().any(|m| m.content.chars().count() > MAX_CHAT_CHARS)
        {
            return Err(error(code::TOO_LONG, "the conversation is too long"));
        }
        let max_tokens = p.max_tokens.unwrap_or(DEFAULT_ANSWER_TOKENS).clamp(1, MAX_ANSWER_TOKENS);
        let prompt = llm::prompt(&p.messages).map_err(|e| error(protocol::bus::code::BAD_REQUEST, e))?;
        let part = |p: ChatPart| serde_json::to_value(p).expect("a part");
        let mut slot = self.engine.lock().await;
        self.used.set(Instant::now());
        if slot.is_none() {
            let spec =
                self.spec.as_ref().ok_or_else(|| error(code::NO_MODEL, "there's no language model here"))?;
            let model =
                self.model().ok_or_else(|| error(code::NO_MODEL, "no language model is installed"))?;
            if let Some(free) = llm::available_memory()
                && free < llm::MIN_AVAILABLE
            {
                return Err(error(
                    code::LOW_MEMORY,
                    format!(
                        "only {} MB of memory is free; the model needs {}",
                        free >> 20,
                        llm::MIN_AVAILABLE >> 20
                    ),
                ));
            }
            let _ = bus.stream(id, part(ChatPart::Loading)).await;
            let engine = Engine::start(spec, &model).await.map_err(|(c, m)| error(c, m))?;
            *slot = Some(engine);
        }
        let result = {
            let engine = slot.as_mut().expect("loaded");
            if let Err(why) = engine.ask(prompt, max_tokens).await {
                Err(Err(why))
            } else {
                // If this request is cancelled (dropped) mid-answer, stop the worker too.
                let mut guard = CancelOnDrop { engine, armed: true };
                let r = read_answer(guard.engine, bus, id, start).await;
                guard.armed = false;
                r
            }
        };
        self.used.set(Instant::now());
        match result {
            Ok(done) => Ok(serde_json::to_value(done).expect("done")),
            Err(Ok(e)) => Err(e),
            // The worker died or hung: start a new one next time.
            Err(Err(why)) => {
                log::warn!("modeld: the language model failed: {why}");
                *slot = None;
                Err(error(code::FAILED, why))
            }
        }
    }
}

/// Cancels the answer under way if dropped while armed.
struct CancelOnDrop<'a> {
    engine: &'a mut Engine,
    armed: bool,
}

impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.engine.cancel();
        }
    }
}

/// Read the worker's answer, streaming it to request `id`. `Err(Ok)` is an error
/// for the caller (the worker carries on), `Err(Err)` a worker that failed.
async fn read_answer(
    engine: &mut Engine,
    bus: &Client,
    id: u64,
    start: Instant,
) -> Result<ChatDone, Result<BusError, String>> {
    let mut read = 0;
    let mut first: Option<f64> = None;
    loop {
        match engine.next(llm::STEP_TIME).await.map_err(Err)? {
            Said::Read { tokens } => {
                read = tokens;
                let _ = bus.stream(id, serde_json::to_value(ChatPart::Writing).expect("part")).await;
            }
            Said::Text(text) => {
                first.get_or_insert_with(|| start.elapsed().as_secs_f64());
                let _ = bus.stream(id, serde_json::to_value(ChatPart::Text(text)).expect("part")).await;
            }
            Said::Done { tokens, finish } => {
                let seconds = start.elapsed().as_secs_f64();
                return Ok(ChatDone {
                    finish: if finish == "stop" { Finish::Stop } else { Finish::Length },
                    tokens,
                    read,
                    first_token_seconds: first.unwrap_or(seconds),
                    seconds,
                });
            }
            Said::Error { message, code: c } => {
                let c = [code::TOO_LONG, code::FAILED].into_iter().find(|k| *k == c).unwrap_or(code::FAILED);
                return Err(Ok(error(c, message)));
            }
            Said::Ready { .. } => {}
        }
    }
}

/// Answer what's asked of `model` until the bus goes away.
pub async fn serve(bus: Client, mut requests: Requests, chat: Rc<Chat>) -> String {
    let running: Rc<RefCell<HashMap<u64, tokio::task::AbortHandle>>> = Rc::default();
    let idle = chat.clone();
    let _idle = AbortOnDrop(
        tokio::task::spawn_local(async move {
            loop {
                tokio::time::sleep(IDLE_CHECK).await;
                idle.let_go_if_idle();
            }
        })
        .abort_handle(),
    );
    while let Some(incoming) = requests.next().await {
        match incoming {
            Incoming::Request { id, method, params, stream, .. } if method == method::CHAT => {
                if !stream {
                    let e =
                        error(protocol::bus::code::BAD_REQUEST, "chat must be sent as a streamed request");
                    let _ = bus.respond(id, Err(e)).await;
                    continue;
                }
                let (bus, chat, list) = (bus.clone(), chat.clone(), running.clone());
                let task = tokio::task::spawn_local(async move {
                    let answer = chat.answer(&bus, id, params).await;
                    list.borrow_mut().remove(&id);
                    let _ = bus.respond(id, answer).await;
                });
                running.borrow_mut().insert(id, task.abort_handle());
            }
            Incoming::Request { id, method, .. } if method == method::CHAT_STATUS => {
                let _ = bus.respond(id, Ok(serde_json::to_value(chat.status()).expect("status"))).await;
            }
            Incoming::Request { id, method, .. } => {
                let e = error(protocol::bus::code::BAD_REQUEST, format!("model has no method {method}"));
                let _ = bus.respond(id, Err(e)).await;
            }
            Incoming::Cancel { id } => {
                if let Some(task) = running.borrow_mut().remove(&id) {
                    task.abort();
                }
            }
        }
    }
    String::new()
}

struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
