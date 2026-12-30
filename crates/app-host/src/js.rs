//! Running an app's JavaScript in QuickJS.
//!
//! The app is its sources, a module per file that QuickJS loads as imports reach
//! it (see [`crate::modules`]), or one ES module bundling them all; either is
//! evaluated after the prelude that sets up `console`, timers and `__moxon`. The
//! native side, `__host`, takes and gives numbers and JSON strings only: JavaScript
//! keeps its own callback table and is called back through `__dispatch(id, kind,
//! data)`, so Rust never holds a JS value between turns of the loop.

use std::rc::Rc;
use std::time::{Duration, Instant};

use rquickjs::function::Opt;
use rquickjs::{
    ArrayBuffer, CatchResultExt, Context, Function, Module, Object, Runtime, promise::PromiseState,
};

use crate::host::{Event, Host, MAX_STORED};
use crate::modules::{App, AppLoader};
use crate::runtime::{Engine, Exit, LoadStats, MEMORY_LIMIT};

const PRELUDE: &str = include_str!("prelude.js");

/// The app's JavaScript.
pub(crate) enum Code {
    /// One ES module, named `name`.
    Bundle { name: String, source: String },
    /// The app's sources, a module each.
    Sources(App),
}

/// An app loaded into QuickJS.
pub(crate) struct JsEngine {
    runtime: Runtime,
    context: Context,
    /// The app being run from its sources.
    app: Option<Rc<App>>,
}

impl JsEngine {
    /// Load `code`, as app `app`, running script `preamble` before it. The inner
    /// error is the app's own: why it wouldn't load.
    pub fn start(
        host: &Host,
        code: Code,
        app: Option<&str>,
        preamble: Option<&str>,
    ) -> Result<Result<JsEngine, String>, String> {
        let js = |e: rquickjs::Error| e.to_string();
        let runtime = Runtime::new().map_err(js)?;
        runtime.set_memory_limit(MEMORY_LIMIT);
        runtime.set_max_stack_size(1024 * 1024);
        runtime.set_host_promise_rejection_tracker(Some(Box::new(|ctx, _promise, reason, handled| {
            if !handled {
                log::error!("unhandled promise rejection: {}", describe(&ctx, reason));
            }
        })));
        let (bundle, sources) = match code {
            Code::Sources(a) => {
                let a = Rc::new(a);
                runtime.set_loader(AppLoader(a.clone()), AppLoader(a.clone()));
                (None, Some(a))
            }
            Code::Bundle { name, source } => (Some((name, source)), None),
        };
        let context = Context::full(&runtime).map_err(js)?;
        let loaded = context.with(|ctx| -> Result<Result<(), String>, String> {
            install_host(&ctx, host).map_err(js)?;
            ctx.eval::<(), _>(PRELUDE).catch(&ctx).map_err(|e| format!("prelude: {e}"))?;
            if let Some(app) = app {
                let api: rquickjs::Object = ctx.globals().get("__moxon").map_err(js)?;
                api.set("app", app).map_err(js)?;
            }
            if let Some(preamble) = preamble {
                ctx.eval::<(), _>(preamble).catch(&ctx).map_err(|e| format!("preamble: {e}"))?;
            }
            let evaluated = match (&bundle, &sources) {
                (Some((name, source)), _) => Module::evaluate(ctx.clone(), name.as_str(), source.as_str()),
                (None, Some(a)) => {
                    // What the SDK's `asset(name)` looks up, which a bundle has built in.
                    let assets = Object::new(ctx.clone()).map_err(js)?;
                    for (name, hash) in &a.assets {
                        assets.set(name.as_str(), hash.as_str()).map_err(js)?;
                    }
                    // The second is its name in an app packed with an SDK before 0.2.
                    ctx.globals().set("__MOXON_ASSETS__", assets.clone()).map_err(js)?;
                    ctx.globals().set("__IDEALOS_ASSETS__", assets).map_err(js)?;
                    match a.load(&a.entry) {
                        Ok(source) => Module::declare(ctx.clone(), a.entry.as_str(), source)
                            .and_then(|m| m.eval().map(|(_, p)| p)),
                        Err(e) => return Ok(Err(e)),
                    }
                }
                (None, None) => unreachable!("code is a bundle or sources"),
            };
            Ok(match evaluated.catch(&ctx) {
                Ok(promise) => {
                    ctx.globals().set("__loaded", promise).map_err(js)?;
                    Ok(())
                }
                Err(e) => Err(caught(&ctx, e)),
            })
        })?;
        Ok(loaded.map(|()| JsEngine { runtime, context, app: sources }))
    }

    /// Evaluate the app's modules and no more, saying how loading since `started` went.
    pub fn load_only(self, started: Instant) -> Result<LoadStats, String> {
        // A module's top level is evaluated by its evaluation's jobs.
        // (They stop at the first that throws, which load_failure then finds.)
        let _ = self.context.with(|ctx| ctx.drain_jobs());
        if let Some(failure) = self.context.with(|ctx| load_failure(&ctx)) {
            return Err(failure);
        }
        let load = started.elapsed();
        let (strip, modules) = self.app.as_ref().map_or((Duration::ZERO, 1), |a| a.stats());
        let heap = self.runtime.memory_usage().malloc_size;
        Ok(LoadStats { load, strip, modules, heap })
    }
}

impl Engine for JsEngine {
    /// Run the pending jobs (promise reactions).
    fn settle(&mut self) -> Result<(), Exit> {
        // The jobs stop at the first that throws; the ones after it still run.
        while let Some(message) = self.context.with(|ctx| {
            let thrown = ctx.drain_jobs().err()?;
            Some(match thrown.into_value(&ctx) {
                Ok(caught) => describe(&ctx, caught),
                Err(e) => e.to_string(),
            })
        }) {
            log::error!("uncaught exception: {message}");
        }
        // A module whose top level threw (or rejected) failed to load.
        match self.context.with(|ctx| load_failure(&ctx)) {
            Some(failure) => Err(Exit::Failed(failure)),
            None => Ok(()),
        }
    }

    fn dispatch(&mut self, events: Vec<Event>) {
        self.context.with(|ctx| {
            let Ok(dispatch) = ctx.globals().get::<_, Function>("__dispatch") else { return };
            for event in events {
                if let Err(e) = dispatch.call::<_, ()>((event.id, event.kind, event.data)).catch(&ctx) {
                    log::error!("uncaught exception: {e}");
                }
            }
        });
    }
}

/// The error a module failed to load with, once its evaluation promise rejected.
fn load_failure(ctx: &rquickjs::Ctx) -> Option<String> {
    let promise: rquickjs::Promise = ctx.globals().get("__loaded").ok()?;
    match promise.state() {
        PromiseState::Rejected => {
            // Reading the result raises the rejection as the pending exception.
            let _ = promise.result::<Value2>();
            let reason = ctx.catch();
            let _ = ctx.globals().remove("__loaded");
            Some(describe(ctx, reason))
        }
        PromiseState::Resolved => {
            let _ = ctx.globals().remove("__loaded");
            None
        }
        PromiseState::Pending => None,
    }
}

type Value2<'js> = rquickjs::Value<'js>;

/// A caught error as text, with the thrown value described.
fn caught<'js>(ctx: &rquickjs::Ctx<'js>, e: rquickjs::CaughtError<'js>) -> String {
    match e {
        rquickjs::CaughtError::Exception(ex) => describe(ctx, ex.into_value()),
        rquickjs::CaughtError::Value(v) => describe(ctx, v),
        rquickjs::CaughtError::Error(e) => e.to_string(),
    }
}

/// A thrown value as text: an Error's message and stack, or its JSON.
fn describe<'js>(ctx: &rquickjs::Ctx<'js>, v: rquickjs::Value<'js>) -> String {
    if let Some(e) = v.as_exception() {
        let name: String = e.get("name").unwrap_or_else(|_| "Error".into());
        let stack = e.stack().unwrap_or_default();
        return format!("{name}: {}\n{}", e.message().unwrap_or_default(), stack.trim_end());
    }
    ctx.json_stringify(v)
        .ok()
        .flatten()
        .and_then(|s| s.to_string().ok())
        .unwrap_or_else(|| "a value that isn't an Error".into())
}

/// The bytes `text` is the base64 of; `None` if it isn't, or they're too many.
fn unbase64(text: &str) -> Option<Vec<u8>> {
    if text.len() / 4 * 3 > MAX_STORED {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut n, mut bits) = (0u32, 0);
    for c in text.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        n = n << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
        }
    }
    Some(out)
}

/// Define `__host`, the functions the prelude builds on: [`Host`]'s.
fn install_host<'js>(ctx: &rquickjs::Ctx<'js>, host: &Host) -> rquickjs::Result<()> {
    let obj = Object::new(ctx.clone())?;

    obj.set(
        "log",
        Function::new(ctx.clone(), |level: String, message: String| Host::log(&level, &message))?,
    )?;
    let h = host.clone();
    obj.set("setTimer", Function::new(ctx.clone(), move |id: u64, ms: f64| h.set_timer(id, ms))?)?;
    let h = host.clone();
    obj.set("clearTimer", Function::new(ctx.clone(), move |id: u64| h.clear_timer(id))?)?;
    let h = host.clone();
    obj.set(
        "request",
        Function::new(
            ctx.clone(),
            move |id: u64, to: String, method: String, params: String, timeout: Opt<f64>| {
                h.request(id, to, method, params, timeout.0);
            },
        )?,
    )?;
    let h = host.clone();
    obj.set(
        "storeBlob",
        Function::new(ctx.clone(), move |id: u64, base64: String| {
            h.store_blob(id, move || unbase64(&base64));
        })?,
    )?;
    let h = host.clone();
    obj.set(
        "stream",
        Function::new(ctx.clone(), move |id: u64, to: String, method: String, params: String| {
            h.stream(id, to, method, params);
        })?,
    )?;
    let h = host.clone();
    obj.set("htmlPage", Function::new(ctx.clone(), move |id: u64, hash: String| h.html_page(id, hash))?)?;
    let h = host.clone();
    obj.set("htmlString", Function::new(ctx.clone(), move |id: u64, html: String| h.html_string(id, html))?)?;
    let h = host.clone();
    obj.set("surface", Function::new(ctx.clone(), move |id: u64, name: String| h.surface(id, name))?)?;
    let h = host.clone();
    obj.set(
        "draw",
        Function::new(ctx.clone(), move |id: u64, width: u32, height: u32, pixels: ArrayBuffer| {
            // SAFETY: copied at once, before any JavaScript could change or free them.
            let rgba = unsafe { pixels.as_bytes() }.unwrap_or_default().to_vec();
            h.draw(id, width, height, rgba);
        })?,
    )?;
    let h = host.clone();
    obj.set("cancel", Function::new(ctx.clone(), move |id: u64| h.cancel(id))?)?;
    let h = host.clone();
    obj.set("exit", Function::new(ctx.clone(), move |code: i32| h.exit(code))?)?;

    // Intl's native side and classes, built when the prelude's `Intl` getter is
    // first touched (see crate::intl).
    obj.set("intl", Function::new(ctx.clone(), |ctx: rquickjs::Ctx<'js>| crate::intl::create(&ctx))?)?;
    obj.set(
        "temporal",
        Function::new(ctx.clone(), |ctx: rquickjs::Ctx<'js>| crate::temporal::create(&ctx))?,
    )?;

    ctx.globals().set("__host", obj)
}
