// libidealos-llm: the few calls modeld's llm-worker makes into llama.cpp, with a
// small C interface of plain types.
//
// llama.cpp's own interface passes structs by value and changes between releases
// (v1.2.0 deprecated the batch API this uses), so the worker doesn't call it from
// Rust. This file is compiled against whichever llama.h is installed (the image's
// idealos-llama-cpp package, or Homebrew's on a Mac), and the worker opens the
// library with dlopen: modeld builds and runs without llama.cpp, and says the
// engine is missing.
//
// One model and one conversation at a time. The context keeps the tokens it has
// read; a prompt that starts with them only reads the rest, so a reply in a long
// conversation doesn't read the whole conversation again. Qwen3.5's attention is
// partly recurrent, which can't be rolled back, so any other prompt starts over.

#include <llama.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    struct llama_model *model;
    struct llama_context *ctx;
    const struct llama_vocab *vocab;
    struct llama_sampler *sampler;
    struct llama_sampler *greedy; // for answers that must be the same each time
    int use_greedy;
    int32_t n_ctx;
    llama_token *read; // the tokens the context holds, in order
    int32_t n_read;
} idealos_llm;

static void say(char *err, size_t len, const char *what) {
    if (err && len) snprintf(err, len, "%s", what);
}

// Only warnings and errors reach the worker's stderr, which modeld keeps.
static void quiet(enum ggml_log_level level, const char *text, void *data) {
    (void)data;
    if (level == GGML_LOG_LEVEL_WARN || level == GGML_LOG_LEVEL_ERROR) fputs(text, stderr);
}

// Load the GGUF model at `path` into memory (not mapped: it fits or fails now)
// with a context of `n_ctx` tokens, using `threads` threads. NULL, and why in
// `err`, if it can't.
idealos_llm *idealos_llm_open(const char *path, int32_t n_ctx, int32_t threads, uint32_t seed,
                              char *err, size_t err_len) {
    llama_log_set(quiet, NULL);
    llama_backend_init();
    struct llama_model_params mp = llama_model_default_params();
    mp.n_gpu_layers = 0;
    mp.load_mode = LLAMA_LOAD_MODE_NONE;
    struct llama_model *model = llama_model_load_from_file(path, mp);
    if (!model) {
        say(err, err_len, "can't load the model");
        return NULL;
    }
    struct llama_context_params cp = llama_context_default_params();
    cp.n_ctx = (uint32_t)n_ctx;
    cp.n_batch = 512;
    // Smaller compute buffers than the default 512 (Spike N); reading slows little.
    cp.n_ubatch = 128;
    cp.n_threads = threads;
    cp.n_threads_batch = threads;
    cp.no_perf = true;
    struct llama_context *ctx = llama_init_from_model(model, cp);
    if (!ctx) {
        llama_model_free(model);
        say(err, err_len, "can't make a context for the model");
        return NULL;
    }
    idealos_llm *llm = calloc(1, sizeof *llm);
    llama_token *read = calloc((size_t)n_ctx, sizeof *read);
    if (!llm || !read) {
        free(llm);
        free(read);
        llama_free(ctx);
        llama_model_free(model);
        say(err, err_len, "out of memory");
        return NULL;
    }
    llm->model = model;
    llm->ctx = ctx;
    llm->vocab = llama_model_get_vocab(model);
    llm->n_ctx = (int32_t)llama_n_ctx(ctx);
    llm->read = read;
    // Qwen's settings for answers without thinking, and a light penalty on
    // repeating: small quantized models otherwise loop.
    struct llama_sampler *s = llama_sampler_chain_init(llama_sampler_chain_default_params());
    llama_sampler_chain_add(s, llama_sampler_init_penalties(llama_vocab_n_tokens(llm->vocab), 64, 1.0f, 0.0f, 1.0f));
    llama_sampler_chain_add(s, llama_sampler_init_top_k(20));
    llama_sampler_chain_add(s, llama_sampler_init_top_p(0.8f, 1));
    llama_sampler_chain_add(s, llama_sampler_init_temp(0.7f));
    llama_sampler_chain_add(s, llama_sampler_init_dist(seed));
    llm->sampler = s;
    llm->greedy = llama_sampler_init_greedy();
    return llm;
}

void idealos_llm_close(idealos_llm *llm) {
    if (!llm) return;
    llama_sampler_free(llm->sampler);
    llama_sampler_free(llm->greedy);
    llama_free(llm->ctx);
    llama_model_free(llm->model);
    free(llm->read);
    free(llm);
}

void idealos_llm_threads(idealos_llm *llm, int32_t threads) {
    llama_set_n_threads(llm->ctx, threads, threads);
}

int32_t idealos_llm_context(const idealos_llm *llm) { return llm->n_ctx; }

// Whether the next answers take the likeliest token each time (1) or sample (0,
// the default): a classification should come out the same every time.
void idealos_llm_greedy(idealos_llm *llm, int32_t on) { llm->use_greedy = on != 0; }

// Read `n` tokens into the context, after the ones it holds. 0, or < 0.
static int32_t feed(idealos_llm *llm, llama_token *tokens, int32_t n) {
    if (llm->n_read + n > llm->n_ctx) return -2;
    for (int32_t at = 0; at < n; at += 512) {
        int32_t part = n - at < 512 ? n - at : 512;
        if (llama_decode(llm->ctx, llama_batch_get_one(tokens + at, part)) != 0) return -3;
    }
    memcpy(llm->read + llm->n_read, tokens, (size_t)n * sizeof *tokens);
    llm->n_read += n;
    return 0;
}

// Read `prompt` (text with the model's special tokens written out). Returns how
// many tokens it had to read (fewer than the prompt's when it starts with what
// the context holds), or < 0: -1 can't tokenize, -2 too long for the context,
// -3 the model failed.
int32_t idealos_llm_prompt(idealos_llm *llm, const char *prompt) {
    int32_t len = (int32_t)strlen(prompt);
    int32_t n = -llama_tokenize(llm->vocab, prompt, len, NULL, 0, false, true);
    if (n <= 0) return -1;
    if (n > llm->n_ctx) return -2;
    llama_token *tokens = malloc((size_t)n * sizeof *tokens);
    if (!tokens) return -1;
    if (llama_tokenize(llm->vocab, prompt, len, tokens, n, false, true) != n) {
        free(tokens);
        return -1;
    }
    int32_t same = 0;
    while (same < llm->n_read && same < n && llm->read[same] == tokens[same]) same++;
    // Keep the context only if the prompt starts with all of it and adds some.
    if (same < llm->n_read || same == n) {
        llama_memory_clear(llama_get_memory(llm->ctx), true);
        llm->n_read = 0;
        same = 0;
    }
    llama_sampler_reset(llm->sampler);
    llama_sampler_reset(llm->greedy);
    int32_t r = feed(llm, tokens + same, n - same);
    free(tokens);
    if (r < 0) {
        llama_memory_clear(llama_get_memory(llm->ctx), true);
        llm->n_read = 0;
        return r;
    }
    return n - same;
}

// Write the next token: its text goes into `out` (at most `out_len` bytes, not
// NUL-terminated) and the length is returned. 0 means the answer is over (its
// end-of-turn token is read, so the next prompt can continue from it); < 0: -2
// the context is full, -3 the model failed, -4 `out` too small.
int32_t idealos_llm_next(idealos_llm *llm, char *out, int32_t out_len) {
    struct llama_sampler *s = llm->use_greedy ? llm->greedy : llm->sampler;
    llama_token t = llama_sampler_sample(s, llm->ctx, -1);
    llama_sampler_accept(s, t);
    int32_t r = feed(llm, &t, 1);
    if (r < 0) return r;
    if (llama_vocab_is_eog(llm->vocab, t)) return 0;
    int32_t n = llama_token_to_piece(llm->vocab, t, out, out_len, 0, false);
    return n < 0 ? -4 : n;
}
