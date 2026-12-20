//! `chat`, `chat_status`, `classify_email` and `write_sql`: the language model ([`crate::llm`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use bus_client::{Client, Incoming, Requests};
use protocol::BusError;
use protocol::model::{
    ChatDone, ChatParams, ChatPart, ChatStatus, ClassifyEmailParams, DEFAULT_ANSWER_TOKENS, EmailClass,
    Finish, MAX_ANSWER_TOKENS, MAX_CHAT_CHARS, MAX_CHAT_MESSAGES, MAX_QUESTION_CHARS, WriteSqlParams,
    WrittenSql, code, method,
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

    /// The model, loaded: started if it isn't, after `loading` is called. Held
    /// until dropped, so one question is answered at a time.
    async fn load(
        &self,
        loading: impl AsyncFnOnce(),
    ) -> Result<tokio::sync::MutexGuard<'_, Option<Engine>>, BusError> {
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
            loading().await;
            let engine = Engine::start(spec, &model).await.map_err(|(c, m)| error(c, m))?;
            *slot = Some(engine);
        }
        Ok(slot)
    }

    /// Answer a `classify_email` request: which category the email is.
    pub async fn classify_email(&self, params: Value) -> Result<Value, BusError> {
        let start = Instant::now();
        let p: ClassifyEmailParams = serde_json::from_value(params)
            .map_err(|e| error(protocol::bus::code::BAD_REQUEST, e.to_string()))?;
        if p.from.chars().count() > MAX_CHAT_CHARS || p.subject.chars().count() > MAX_CHAT_CHARS {
            return Err(error(code::TOO_LONG, "the email's sender or subject is too long"));
        }
        let prompt = llm::email_prompt(&p.from, &p.subject, &p.text);
        let answer = self.complete(prompt, CATEGORY_TOKENS).await?;
        let category = llm::category_of(&answer).ok_or_else(|| {
            error(code::FAILED, format!("the model answered {:?}, not a category", answer.trim()))
        })?;
        let class = EmailClass { category: category.into(), seconds: start.elapsed().as_secs_f64() };
        Ok(serde_json::to_value(class).expect("class"))
    }

    /// Answer a `write_sql` request: a query for the question.
    pub async fn write_sql(&self, params: Value) -> Result<Value, BusError> {
        let start = Instant::now();
        let p: WriteSqlParams = serde_json::from_value(params)
            .map_err(|e| error(protocol::bus::code::BAD_REQUEST, e.to_string()))?;
        if p.question.trim().is_empty() {
            return Err(error(protocol::bus::code::BAD_REQUEST, "there's no question"));
        }
        if p.question.chars().count() > MAX_QUESTION_CHARS {
            return Err(error(code::TOO_LONG, "the question is too long"));
        }
        let answer = self.complete(llm::sql_prompt(&p.question, &llm::today()), SQL_TOKENS).await?;
        let sql = llm::extract_sql(&answer);
        if sql.is_empty() {
            return Err(error(code::FAILED, "the model wrote no query"));
        }
        let written = WrittenSql { sql, seconds: start.elapsed().as_secs_f64() };
        Ok(serde_json::to_value(written).expect("written"))
    }

    /// The model's whole answer to `prompt`, its likeliest each time.
    async fn complete(&self, prompt: String, max_tokens: u32) -> Result<String, BusError> {
        let mut slot = self.load(async || {}).await?;
        let result = {
            let engine = slot.as_mut().expect("loaded");
            match engine.ask(prompt, max_tokens, true).await {
                Err(why) => Err(Err(why)),
                Ok(()) => {
                    let mut guard = CancelOnDrop { engine, armed: true };
                    let r = read_all(guard.engine).await;
                    guard.armed = false;
                    r
                }
            }
        };
        self.used.set(Instant::now());
        match result {
            Ok(answer) => Ok(answer),
            Err(Ok(e)) => Err(e),
            Err(Err(why)) => {
                log::warn!("modeld: the language model failed: {why}");
                *slot = None;
                Err(error(code::FAILED, why))
            }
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
        let mut slot = self
            .load(async || {
                let _ = bus.stream(id, serde_json::to_value(ChatPart::Loading).expect("a part")).await;
            })
            .await?;
        let result = {
            let engine = slot.as_mut().expect("loaded");
            if let Err(why) = engine.ask(prompt, max_tokens, false).await {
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

/// The most tokens a category takes ("promotions" is 2 or 3).
const CATEGORY_TOKENS: u32 = 8;
/// The most tokens of a query.
const SQL_TOKENS: u32 = 300;

/// Read the worker's whole answer. Errors as [`read_answer`]'s.
async fn read_all(engine: &mut Engine) -> Result<String, Result<BusError, String>> {
    let mut text = String::new();
    loop {
        match engine.next(llm::STEP_TIME).await.map_err(Err)? {
            Said::Text(t) => text.push_str(&t),
            Said::Done { .. } => return Ok(text),
            Said::Error { message, code: c } => {
                let c = [code::TOO_LONG, code::FAILED].into_iter().find(|k| *k == c).unwrap_or(code::FAILED);
                return Err(Ok(error(c, message)));
            }
            Said::Read { .. } | Said::Ready { .. } => {}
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
            Incoming::Request { id, method, params, .. }
                if method == method::CLASSIFY_EMAIL || method == method::WRITE_SQL =>
            {
                let (bus, chat, list) = (bus.clone(), chat.clone(), running.clone());
                let task = tokio::task::spawn_local(async move {
                    let answer = if method == method::WRITE_SQL {
                        chat.write_sql(params).await
                    } else {
                        chat.classify_email(params).await
                    };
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
