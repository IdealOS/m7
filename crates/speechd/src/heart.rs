//! The `heart` voice: Heart v4, a voice small enough (1.3 MB with everything it
//! needs) to be built in, so it's there without installing anything.
//!
//! It isn't a sherpa-onnx model. Its files, in `third_party/heart`, are a
//! WebAssembly module that makes speech from numbered sounds, and JavaScript that
//! turns English into those sounds, with a small net of its own (also
//! WebAssembly) for how words are said. Here Wasmtime runs the modules, compiling
//! them as the voice is loaded, and QuickJS runs the scripts, with `heart.js` over
//! them and `heart-host.js` under. Neither module imports anything, and the scripts get only what [`Sounds`]
//! gives them. The engine they run in is sandboxed besides (see [`crate::engine`]).

use std::cell::RefCell;
use std::rc::Rc;

use rquickjs::loader::{BuiltinLoader, BuiltinResolver};
use rquickjs::{ArrayBuffer, CatchResultExt, Context, Ctx, Exception, Function, Module, Object, Persistent};
use rquickjs::{Promise, Runtime, TypedArray};
use serde_json::Value;
use wasmtime::{
    Config, Engine, Instance, Memory, Store, StoreLimits, StoreLimitsBuilder, WasmParams, WasmResults,
};

use crate::pieces::pieces;

/// Samples per second.
pub const RATE: u32 = 24_000;
/// The engine's address space with this voice: Wasmtime sets aside 4 GB of it
/// (and guards) for each module's memory, which touches a few MB.
pub const ADDRESS_SPACE: u64 = 16 * 1024 * 1024 * 1024;

/// The most memory either module may have. The voice uses about 10 MB.
const MODULE_MEMORY: usize = 128 * 1024 * 1024;
/// The most the scripts may have. They use about 10 MB.
const SCRIPT_MEMORY: usize = 64 * 1024 * 1024;
/// The most sounds the voice takes at once, one at each end included.
const MOST_SOUNDS: usize = 512;
/// Said for text with nothing in it to say (a tenth of a second).
const NOTHING: usize = RATE as usize / 10;

const VOICE: &[u8] = include_bytes!("../../../third_party/heart/v4.pdn");
const SPEAKER: &[u8] = include_bytes!("../../../third_party/heart/pdn_r.wasm");
const WORDS: &[u8] = include_bytes!("../../../third_party/heart/us.plx2");
const WORD_NET: &[u8] = include_bytes!("../../../third_party/heart/plx2_nn.wasm");
const VOCABULARY: &str = include_str!("../../../third_party/heart/tokenizer.json");
/// What `heart.js` imports.
const SCRIPTS: &[(&str, &str)] = &[
    ("heart-host.js", include_str!("heart-host.js")),
    ("plx2.mjs", include_str!("../../../third_party/heart/plx2.mjs")),
    ("misaki_lite.mjs", include_str!("../../../third_party/heart/misaki_lite.mjs")),
    ("misaki.js", include_str!("../../../third_party/heart/misaki.js")),
    ("espeak_chain.mjs", include_str!("../../../third_party/heart/espeak_chain.mjs")),
    ("tokenizer.mjs", include_str!("../../../third_party/heart/tokenizer.mjs")),
];

/// The voice, loaded.
pub struct Heart {
    sounds: Sounds,
    speaker: Speaker,
}

impl Heart {
    pub fn load() -> Result<Heart, String> {
        let engine = engine()?;
        Ok(Heart { sounds: Sounds::load(&engine)?, speaker: Speaker::load(&engine)? })
    }

    /// Say `text`: samples from -1 to 1, at [`RATE`].
    pub fn generate(&mut self, text: &str) -> Result<Vec<f32>, String> {
        let mut samples = Vec::new();
        for sentence in pieces(text) {
            for ids in self.sounds.of(&sentence)? {
                // Only the two ends: nothing in it is said.
                if ids.len() > 2 {
                    self.speaker.say(&ids, &mut samples)?;
                }
            }
        }
        if samples.is_empty() {
            samples.resize(NOTHING, 0.0);
        }
        Ok(samples)
    }
}

/// Wasmtime, as the engine's sandbox needs it.
fn engine() -> Result<Engine, String> {
    let mut config = Config::new();
    // On Linux it would write a module's first memory to a memfd, to map: a file,
    // and the sandbox kills what writes one of those (`RLIMIT_FSIZE` is 0).
    config.memory_init_cow(false);
    Engine::new(&config).map_err(|e| format!("can't start Wasmtime: {e:#}"))
}

/// A WebAssembly module running, with nothing imported.
struct Wasm {
    store: Store<StoreLimits>,
    instance: Instance,
    memory: Memory,
}

impl Wasm {
    fn load(engine: &Engine, code: &[u8]) -> Result<Wasm, String> {
        let start = || {
            let module = wasmtime::Module::new(engine, code)?;
            let limits = StoreLimitsBuilder::new().memory_size(MODULE_MEMORY).build();
            let mut store = Store::new(engine, limits);
            store.limiter(|limits| limits);
            let instance = Instance::new(&mut store, &module, &[])?;
            Ok::<_, wasmtime::Error>((store, instance))
        };
        let (mut store, instance) = start().map_err(|e| format!("can't start a module: {e:#}"))?;
        let memory = instance.get_memory(&mut store, "memory").ok_or("a module has no memory")?;
        Ok(Wasm { store, instance, memory })
    }

    fn call<P: WasmParams, R: WasmResults>(&mut self, name: &str, params: P) -> Result<R, String> {
        self.instance
            .get_typed_func::<P, R>(&mut self.store, name)
            .and_then(|f| f.call(&mut self.store, params))
            .map_err(|e| format!("{name} failed: {e:#}"))
    }

    fn write(&mut self, at: i32, bytes: &[u8]) -> Result<(), String> {
        self.memory.write(&mut self.store, at as u32 as usize, bytes).map_err(|e| e.to_string())
    }

    /// `n` 32-bit words at `at`.
    fn read(&self, at: i32, n: i32) -> Result<Vec<[u8; 4]>, String> {
        let (at, n) = (at as u32 as usize, usize::try_from(n).map_err(|_| "a module gave a length below 0")?);
        let end = n.checked_mul(4).and_then(|len| at.checked_add(len));
        let bytes = end.and_then(|end| self.memory.data(&self.store).get(at..end));
        Ok(bytes.ok_or("a module pointed outside its memory")?.as_chunks().0.to_vec())
    }
}

/// `values` as the modules keep them.
fn words(values: &[i32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// Makes speech from sounds.
struct Speaker {
    wasm: Wasm,
    /// Where the module reads the sounds from.
    ids: i32,
    /// What its noise starts from, another for each part said.
    seed: i32,
}

impl Speaker {
    fn load(engine: &Engine) -> Result<Speaker, String> {
        let mut wasm = Wasm::load(engine, SPEAKER)?;
        let model = Weights::parse(VOICE).ok_or("the voice's file isn't as expected")?;
        let mut put = |bytes: &[u8]| -> Result<i32, String> {
            let at: i32 = wasm.call("pdn_alloc", bytes.len() as i32)?;
            wasm.write(at, bytes)?;
            Ok(at)
        };
        let weights = put(model.weights)?;
        let tensors = put(&model.tensors)?;
        let integers = put(&model.integers)?;
        let floats = put(&model.floats)?;
        let ids = put(&[0; 4 * MOST_SOUNDS])?;
        // 8-bit sums (2) for every part of it that has them (0x7f), as the
        // bundle does: about 1.8 times as fast on a Pi 4 as 32-bit ones.
        let count = (model.tensors.len() / TENSOR) as i32;
        let missing: i32 = wasm.call("pdn_init_opt", (weights, tensors, count, integers, floats, 2, 0x7f))?;
        if missing != 0 {
            return Err(format!("the voice's file is missing {missing} parts"));
        }
        Ok(Speaker { wasm, ids, seed: 1 })
    }

    /// Say `ids`, adding the samples to `out`.
    fn say(&mut self, ids: &[i32], out: &mut Vec<f32>) -> Result<(), String> {
        if ids.len() > MOST_SOUNDS {
            return Err(format!("{} sounds at once are too many", ids.len()));
        }
        self.wasm.write(self.ids, &words(ids))?;
        let () = self.wasm.call("pdn_noise_mode", (0, self.seed))?;
        self.seed = self.seed.wrapping_add(1);
        // The speed is as it was trained to speak.
        let _frames: i32 = self.wasm.call("pdn_text", (self.ids, ids.len() as i32, 1.0f32))?;
        let samples: i32 = self.wasm.call("pdn_decode", ())?;
        let at: i32 = self.wasm.call("pdn_wave", ())?;
        out.extend(self.wasm.read(at, samples)?.into_iter().map(f32::from_le_bytes));
        Ok(())
    }
}

/// Bytes the module's description of a tensor takes.
const TENSOR: usize = 64;

/// A `.pdn` file: "PDN1", the length of a JSON header, the header, the weights.
struct Weights<'a> {
    weights: &'a [u8],
    /// Each tensor, [`TENSOR`] bytes: 24 for its name (NUL-terminated), then
    /// numbers for its type and where and how big it is.
    tensors: Vec<u8>,
    /// The model's settings, whole ones and not.
    integers: Vec<u8>,
    floats: Vec<u8>,
}

impl Weights<'_> {
    /// As the bundle's own `pdn.mjs` reads it.
    fn parse(file: &[u8]) -> Option<Weights<'_>> {
        let (length, rest) = file.strip_prefix(b"PDN1")?.split_first_chunk()?;
        let (header, weights) = rest.split_at_checked(u32::from_le_bytes(*length) as usize)?;
        let header: Value = serde_json::from_slice(header).ok()?;
        let mut tensors = Vec::new();
        for t in header["tensors"].as_array()? {
            let number = |key: &str| t[key].as_i64().unwrap_or(0) as i32;
            let kind = ["f32", "f16", "q8", "q4", "i32", "q6"].iter().position(|k| t["dtype"] == *k)?;
            let count = match t["shape"].as_array() {
                Some(shape) => shape.iter().map(|n| n.as_i64().unwrap_or(0) as i32).product(),
                None => number("rows") * number("cols"),
            };
            let (rows, cols) = match number("rows") {
                0 => (1, count),
                rows => (rows, number("cols")),
            };
            let name = t["name"].as_str()?.as_bytes();
            let mut field = [0; 24];
            let short = name.len().min(23);
            field[..short].copy_from_slice(&name[..short]);
            tensors.extend_from_slice(&field);
            let [bits, group, groups, scales] = ["bits", "group", "ngroups", "soff"].map(number);
            let numbers = [kind as i32, rows, cols, number("off"), bits, group, groups, scales, count];
            tensors.extend(words(&numbers));
            tensors.resize(tensors.len().next_multiple_of(TENSOR), 0);
        }
        let settings = &header["cfg"];
        let whole = settings["icfg"].as_array()?.iter().map(|n| n.as_i64().unwrap_or(0) as i32);
        // The module reads settings a file may be too old to have: they're 0.
        let integers = words(&whole.chain([0; 8]).collect::<Vec<_>>());
        let floats = settings["fcfg"].as_array()?.iter();
        let floats = floats.flat_map(|n| (n.as_f64().unwrap_or(0.0) as f32).to_le_bytes()).collect();
        Some(Weights { weights, tensors, integers, floats })
    }
}

/// Turns English into the sounds the voice is given.
struct Sounds {
    /// `heart.js`'s `sounds`. Dropped before the context it's from.
    of: Persistent<Function<'static>>,
    context: Context,
}

impl Sounds {
    fn load(engine: &Engine) -> Result<Sounds, String> {
        let net = Wasm::load(engine, WORD_NET)?;
        let start = || {
            let runtime = Runtime::new()?;
            runtime.set_memory_limit(SCRIPT_MEMORY);
            runtime.set_max_stack_size(1024 * 1024);
            let mut resolver = BuiltinResolver::default();
            let mut loader = BuiltinLoader::default();
            for (name, code) in SCRIPTS {
                resolver.add_module(*name);
                loader.add_module(*name, *code);
            }
            runtime.set_loader(resolver, loader);
            Context::full(&runtime)
        };
        let context = start().map_err(|e| format!("can't start QuickJS: {e}"))?;
        let of = context.with(|ctx| {
            let load = || {
                give(&ctx, net)?;
                let (module, done) =
                    Module::declare(ctx.clone(), "heart.js", include_str!("heart.js"))?.eval()?;
                done.finish::<()>()?;
                Ok(Persistent::save(&ctx, module.get::<_, Function>("sounds")?))
            };
            load().catch(&ctx).map_err(|e| format!("the voice's scripts failed: {e}"))
        })?;
        Ok(Sounds { of, context })
    }

    /// `sentence`'s sounds, in parts the voice can say.
    fn of(&self, sentence: &str) -> Result<Vec<Vec<i32>>, String> {
        self.context.with(|ctx| {
            let sounds = || self.of.clone().restore(&ctx)?.call::<_, Promise>((sentence,))?.finish();
            sounds().catch(&ctx).map_err(|e| format!("can't work out how to say it: {e}"))
        })
    }
}

/// Give the scripts what `heart.js` and `heart-host.js` say the host does.
fn give(ctx: &Ctx, net: Wasm) -> rquickjs::Result<()> {
    let globals = ctx.globals();
    globals.set("lexicon", TypedArray::<u8>::new(ctx.clone(), WORDS)?)?;
    globals.set("vocabulary", VOCABULARY)?;
    let utf8 = |ctx: Ctx, buffer: ArrayBuffer, at: usize, length: usize| {
        let bytes = part(&ctx, &buffer, at, length)?;
        Ok::<_, rquickjs::Error>(String::from_utf8_lossy(&bytes).into_owned())
    };
    globals.set("utf8", Function::new(ctx.clone(), utf8)?)?;

    let net = Rc::new(RefCell::new(net));
    let functions = Object::new(ctx.clone())?;
    let n = net.clone();
    let alloc = move |ctx: Ctx, bytes: i32| thrown(&ctx, n.borrow_mut().call::<_, i32>("plx2_alloc", bytes));
    functions.set("alloc", Function::new(ctx.clone(), alloc)?)?;
    let n = net.clone();
    let write = move |ctx: Ctx, buffer: ArrayBuffer, at: usize, length: usize| {
        let bytes = part(&ctx, &buffer, at, length)?;
        thrown(&ctx, n.borrow_mut().write(at as i32, &bytes))
    };
    functions.set("write", Function::new(ctx.clone(), write)?)?;
    let n = net.clone();
    let init = move |ctx: Ctx, dim: i32, blocks: i32, chars: i32, sounds: i32, mode: i32, weights: i32| {
        let params = (dim, blocks, chars, sounds, mode, weights);
        thrown(&ctx, n.borrow_mut().call::<_, i32>("plx2_init", params))
    };
    functions.set("init", Function::new(ctx.clone(), init)?)?;
    let predict = move |ctx: Ctx, ids: Vec<i32>, at: i32, out: i32| {
        let mut net = net.borrow_mut();
        let mut said = || {
            net.write(at, &words(&ids))?;
            let count: i32 = net.call("plx2_predict", (at, ids.len() as i32, out))?;
            net.read(out, count)
        };
        let said = thrown(&ctx, said())?;
        Ok::<_, rquickjs::Error>(said.into_iter().map(i32::from_le_bytes).collect::<Vec<_>>())
    };
    functions.set("predict", Function::new(ctx.clone(), predict)?)?;
    globals.set("net", functions)
}

/// `length` bytes of `buffer` from `at`, copied.
fn part(ctx: &Ctx, buffer: &ArrayBuffer, at: usize, length: usize) -> rquickjs::Result<Vec<u8>> {
    // SAFETY: copied before any script runs again, which could change or free it.
    let bytes = unsafe { buffer.as_bytes() };
    let part = bytes.and_then(|b| b.get(at..at.checked_add(length)?)).map(<[u8]>::to_vec);
    thrown(ctx, part.ok_or("outside the buffer".into()))
}

/// `result`, its error thrown as a script's.
fn thrown<T>(ctx: &Ctx, result: Result<T, String>) -> rquickjs::Result<T> {
    result.map_err(|e| Exception::throw_message(ctx, &e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_the_bundles_reference_sentences_as_it_does() {
        // From the bundle's check.json.
        let sounds = Sounds::load(&engine().unwrap()).unwrap();
        let reference: Value = serde_json::from_str(include_str!("../testdata/heart-check.json")).unwrap();
        for (text, ids) in
            reference["texts"].as_array().unwrap().iter().zip(reference["ids"].as_array().unwrap())
        {
            let said = serde_json::to_value(sounds.of(text.as_str().unwrap()).unwrap()).unwrap();
            assert_eq!(said, serde_json::json!([ids]), "{text}");
        }
    }

    #[test]
    fn makes_speech_of_about_the_right_length() {
        let mut heart = Heart::load().unwrap();
        let one = heart.generate("The quick brown fox jumps over the lazy dog near the river bank.").unwrap();
        let secs = one.len() as f32 / RATE as f32;
        assert!((3.0..6.0).contains(&secs), "{secs} s");
        let loudest = one.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!((0.1..=1.5).contains(&loudest), "{loudest}");
        let two = heart.generate("Hello there, my good friend. How are you today?").unwrap();
        let first = heart.generate("Hello there, my good friend.").unwrap();
        assert!(two.len() > first.len(), "both sentences are said");
    }

    #[test]
    fn a_long_sentence_is_said_in_parts() {
        let sounds = Sounds::load(&engine().unwrap()).unwrap();
        // Money is said in many more letters than it's written in.
        let long = vec!["$4,825,397.52"; 24].join(", ");
        for text in [long.clone(), long.replace(", ", " ")] {
            let parts = sounds.of(&text).unwrap();
            assert!(parts.len() > 1);
            assert!(parts.iter().all(|p| (3..=MOST_SOUNDS).contains(&p.len())), "{parts:?}");
        }
    }

    #[test]
    fn text_with_nothing_to_say_is_a_short_silence() {
        let mut heart = Heart::load().unwrap();
        for text in ["🙂", "\u{200b}", "漢字"] {
            assert!(!heart.generate(text).unwrap().is_empty(), "{text}");
        }
        assert_eq!(heart.generate("").unwrap(), vec![0.0; NOTHING]);
    }
}
