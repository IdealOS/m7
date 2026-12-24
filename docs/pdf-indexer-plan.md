# PDF indexer for IdealOS: plan

> **Read this first (IdealOS context).** This plan was drafted in a chat, before looking at the IdealOS repo. It describes the pipeline, the models and the training on its own terms: Python, poppler, a standalone SQLite file and systemd on Raspberry Pi OS. IdealOS already has pieces that should replace several of those, so **adapt the Pi side to IdealOS's architecture rather than following this plan literally**:
>
> - **Storage and search:** `dbd` already keeps SQLite with an FTS5 index (`docs/implementation-plan.md`). Store each PDF, its page text, its summary and its invoice fields as documents through `dbd`, following the `maild` pattern (a service writes documents; apps read them with live queries), instead of a separate `pdfindex` database.
> - **Text extraction:** Spike H (`docs/spikes.md`) chose hayro, a pure Rust PDF library, with a text `Device` in `spikes/pdf-bench`. Use that, in a sandboxed worker with a memory cap and time limit as Spike H recommends, instead of `pdftotext`. Keep OCR (Tesseract) only for scanned PDFs, if it can be added to the image.
> - **Trigger:** processing starts when PDFs are imported with the IdealOS Files app. Expose a clear entry point for that import; the folder watcher in this plan is only a fallback.
> - **Pi-side code:** write it in Rust, as a service like the others, running llama.cpp (a subprocess or bindings) for the models. Python stays on the training server only.
> - **RAM budget:** the 1.6 GB budget below assumed a bare OS. With IdealOS's own services and compositor running, less is free. Measure available RAM under a normal IdealOS session first, and shrink the summarizer (Llama-3.2-1B or Qwen3-0.6B) or run it only when the device is idle if needed.
> - **The Pi is shared:** follow `AGENTS.md` (a worktree and branch per feature, PRs, and an exclusive lease via `tools/pi-claim` for benchmarks and RAM measurements).
>
> The model choices, RAM budget, training data, distillation process, server training steps and evaluation gates still apply as written. The training server has 128 GB RAM and an NVIDIA V100 (32 GB). All invoices are USD. Before building, propose how this maps onto IdealOS (which crates, services and document types) and confirm with the user.
>
> Living version of this plan: https://claude.ai/artifact/NAkuvosZ8Ct8DyyxfVee6g


Dec 7, 2026 · @Josh

## Goal and constraints

Build a fully local PDF indexer on a Raspberry Pi 4 (2 GB RAM). It makes every PDF full-text searchable and adds a type-specific summary or structured fields. A separate Linux server with a large NVIDIA GPU is used **only** to fine-tune the models; it plays no part at inference time.

**Document mix:** research papers, product/equipment manuals, and expense reports / invoices (some scanned).

**Hard constraints**

- All inference, OCR, indexing and search run on the Pi, offline. No network calls in the Pi pipeline.
- Peak RAM for the whole Pi pipeline stays under about 1.6 GB, leaving room for the OS. Only one model is loaded at a time.
- Models ship to the Pi as quantized GGUF files run with llama.cpp (`llama-server` or `llama-cli`).
- The server trains with Hugging Face Transformers + TRL; the implementing session decides its exact versions.

**Success criteria**

1. A dropped PDF is full-text searchable within 2 minutes (no OCR) or 15 minutes (20-page scan).
2. Classifier accuracy is at least 95% on a held-out set of the user's own PDFs (paper / manual / invoice / other).
3. Invoice extraction returns valid JSON for 100% of invoices, with vendor, date and total correct on at least 90%.
4. Paper and manual summaries are 80–200 words, cover the main points, and contain no invented facts in a spot-check of 20 documents.
5. The pipeline survives a reboot and resumes its queue without reprocessing finished files.

## Architecture

```
GPU server (training only):
  Training data -> Teacher model -> Fine-tune (TRL) -> Export to GGUF
                                                        | GGUF files copied to the Pi
Raspberry Pi 4 (2 GB, offline):                         v
  Import/queue -> Extract text (OCR if scanned) -> Index page text (searchable at once)
     -> Classify type (GGUF models, one loaded at a time)
          invoice -> extract fields as JSON
          paper   -> use the abstract
          manual  -> chunk summaries + outline
     -> Store: full-text index, summaries, outlines, invoice fields -> Search
```

Text is indexed before any model runs, so a model failure never blocks search. The Pi loads one GGUF model at a time for classifying and for the per-type step. Invoices take seconds; only manuals (and papers without a usable abstract) take the slow summary path.

## Pi pipeline

A single Python service (`pdfindex`) runs under systemd. It processes one file at a time through a job queue stored in SQLite, so a crash or reboot resumes where it stopped.

**OS and packages:** Raspberry Pi OS Lite 64-bit (needed for llama.cpp ARM64 builds). Install `poppler-utils`, `ocrmypdf`, `tesseract-ocr`, `tesseract-ocr-eng`, and swap in the `tessdata_fast` English model. Build llama.cpp from source with `-DGGML_NATIVE=ON`. Add a heatsink and fan; sustained load otherwise throttles the CPU.

**Integration with the host OS:** the indexer is a standalone service with a small, documented entry point. The user's own OS (IdealOS) will call it from its Files app after an import; that integration is out of scope for this plan. The indexer only needs to provide the entry points below and stay independent of any particular file manager.

### Stages

1. **Trigger.** Provide two entry points: (a) `pdfindex add <path> [<path>...]`, a CLI command that queues files and returns immediately (exit code 0 = queued), for the host OS to call after an import; and (b) an optional folder watcher on a configurable directory (`watchdog`, acting on the file-closed event) for testing and standalone use. Also provide `pdfindex status <path>` so a caller can check progress. Ignore anything that is not a `.pdf`. Hash each file (SHA-256) and skip it if the hash is already in `documents`. Insert a `jobs` row with stage `extract`.
2. **Extract text.** Run `pdftotext -layout` per page. If fewer than 50 characters per page on average, mark the file as needing OCR.
3. **OCR (scans only).** `ocrmypdf --skip-text -j 2 -O 0 --output-type pdf in.pdf out.pdf`, then extract text again. Keep the OCR'd PDF in `~/library/`, never overwrite the original.
4. **Index.** Insert the page text into the FTS5 table right away, so the document is searchable before any model runs.
5. **Classify.** Load the classifier GGUF. Prompt it with the first \~1,500 characters of page 1 plus the filename. A llama.cpp GBNF grammar restricts the output to `paper | manual | invoice | other`. Store the type.
6. **Route by type:**
   - **invoice** → load the extractor GGUF, prompt it with the first 2 pages of text, and constrain output with a JSON grammar (schema below). Validate it with Python (date parses, total is a number); on failure retry once, then flag it `needs_review`.
   - **paper** → find the abstract with a regex (text between "Abstract" and "Introduction" / "1." headings). If it's found and is under 300 words, store it as the summary with `summary_source = 'abstract'`. Otherwise use the manual path.
   - **manual** → map-reduce summary: split the text into \~1,000-token chunks on paragraph boundaries; summarize each chunk with the summary GGUF (60–100 words); then combine the chunk summaries (in batches if they exceed \~1,500 tokens) into one 80–200 word summary. Separately, extract an outline from PDF bookmarks (`pdfinfo` / `pypdf` outline), falling back to heading-like lines (numbered, short, title case).
   - **other** → index only; optionally run the manual path if the user turns it on.
7. **Store results.** Write the summary, fields and outline to SQLite. Summaries and outlines are also indexed in FTS5, so they are searchable.
8. **Done.** Mark the job `done`. Log the time per stage, for tuning.

### Database schema (SQLite)

```sql
CREATE TABLE documents (
  id INTEGER PRIMARY KEY, sha256 TEXT UNIQUE, path TEXT, filename TEXT,
  pages INTEGER, ocr_applied INTEGER, doc_type TEXT,
  summary TEXT, summary_source TEXT,   -- 'abstract' | 'model'
  outline TEXT,                        -- JSON list of headings
  added_at TEXT, status TEXT           -- queued | done | needs_review | error
);
CREATE TABLE invoices (
  document_id INTEGER REFERENCES documents(id),
  vendor TEXT, invoice_date TEXT, total REAL, currency TEXT,
  category TEXT, invoice_number TEXT, raw_json TEXT
);
CREATE TABLE jobs (
  document_id INTEGER, stage TEXT, attempts INTEGER DEFAULT 0,
  last_error TEXT, updated_at TEXT
);
CREATE VIRTUAL TABLE pages_fts USING fts5(
  text, document_id UNINDEXED, page UNINDEXED, tokenize='porter unicode61'
);
CREATE VIRTUAL TABLE meta_fts USING fts5(
  filename, summary, outline, document_id UNINDEXED
);
```

### Invoice JSON schema

```json
{"vendor": "string", "invoice_date": "YYYY-MM-DD", "invoice_number": "string|null",
 "total": 0.0, "category": "travel|lodging|meals|supplies|software|other"}
```

### Search interface

A CLI first (`pdfindex search "query"`, with filters `--type`, `--vendor`, `--after`, `--min-total`) that returns the filename, page, a highlighted snippet (FTS5 `snippet()`) and the summary. A small local web UI (Flask, LAN only) is a later, optional milestone.

### Runtime model handling

Run each model with `llama-cli` as a subprocess per job (or `llama-server` started and stopped per stage), with `--ctx-size 2048` and `--threads 4`. Small chunks keep every prompt within 2,048 tokens, which keeps the memory the model needs while running small. Never keep two models in memory at once. Batch the queue by stage when several files are waiting, so each model is loaded once per batch.

## Models

Three fine-tuned models ship to the Pi. Each loads alone, so the budget is per model, not combined. RAM figures are estimates; measure them on the Pi in milestone 1.

| Role | Base model (start point) | Fallback | Quantization | Approx. RAM loaded | Context |
| --- | --- | --- | --- | --- | --- |
| Classifier | SmolLM2-360M-Instruct | SmolLM2-135M-Instruct | Q8\_0 | \~0.45 GB | 2,048 |
| Invoice extractor | SmolLM2-360M-Instruct | Qwen2.5-0.5B-Instruct | Q8\_0 | \~0.45 GB | 2,048 |
| Summarizer | Qwen3-0.6B (or a newer model that size) | Llama-3.2-1B-Instruct, then Qwen2.5-1.5B-Instruct (only if the 0.6B fails the gates) | Q8\_0 (compare Q4\_K\_M) | \~0.4–0.6 GB | 2,048 |

- **One shared model** is the first choice: a single 0.6B model fine-tuned on classifying, invoice extraction and summarizing, each with its own prompt, so only one model ships to the Pi and is ever loaded. If it misses any task's gate after milestones 3 and 4, split that task out to its own model from the table above.
- **Summarizer:** start with Qwen3-0.6B. Summarizing is a narrow task, and distilling from the 32B teacher is what makes a small model good enough at it. Move up to Llama-3.2-1B, then Qwen2.5-1.5B, only if the 0.6B fails the faithfulness or human-read gates and the larger model's RAM peak still fits. Check each base model's license before use.
- **Quantization:** Q8\_0 for models under 1B, since they lose more quality from 4-bit; compare Q4\_K\_M on the eval set. Q4\_K\_M only for a larger summarizer, if one is needed.
- **Teacher model (server only):** a 32B-class instruct model at 4-bit (Q4\_K\_M, about 20 GB), which fits the V100's 32 GB with room for context (e.g. Qwen2.5-32B-Instruct, or a newer equivalent). Serve it with llama.cpp's llama-server (CUDA build) for batch generation; use vLLM only if the installed version still supports the V100 (compute capability 7.0). Expect roughly 5,000–10,000 summaries to take a day or more; run it as an overnight batch.

## Training data

The user's own PDFs matter more than any public set. Reserve 20% of them as a held-out test set before any training, and never train on it. Public data fills out volume; the teacher model writes labels where none exist.

| Task | Public sources | User's own data | Labels come from | Target size |
| --- | --- | --- | --- | --- |
| Classification | [RVL-CDIP](https://huggingface.co/datasets/aharley/rvl_cdip) (scanned docs; classes include invoice, scientific publication, manual-like) — OCR a sample; [FinePDFs](https://huggingface.co/datasets/HuggingFaceFW/finepdfs) text for papers / manuals / other | All available, labeled by hand (fast: one word each) | Dataset labels + hand labels | 3,000–5,000 examples, balanced across the 4 classes |
| Invoice extraction | CORD, SROIE (receipts with labeled fields) | 50–200 real invoices | Teacher model drafts JSON → human checks every one | 1,000–2,000 examples |
| Chunk summaries | FinePDFs English, filtered to manual-like and paper-like documents | Manuals and papers, chunked | Teacher model | 5,000–10,000 chunk/summary pairs |
| Combining summaries | [GovReport](https://huggingface.co/datasets/ccdv/govreport-summarization), arXiv / PubMed summarization sets | Teacher-made summaries of own docs | Human-written (public) + teacher | 1,000–2,000 examples |

### Distillation process (server)

1. Extract text from source PDFs with the **same** extraction code the Pi uses (`pdftotext -layout`, plus OCR for scans), so training text has the same noise as real input.
2. Chunk with the Pi's chunker (\~1,000 tokens, paragraph boundaries), using the summarizer base model's tokenizer.
3. Prompt the teacher with a fixed style guide: 60–100 words per chunk, plain language, only facts present in the chunk, no preamble. For the combine step: 80–200 words, lead with what the document is and who it's for.
4. Filter automatically: drop outputs outside the length limits, outputs that begin with filler ("This chunk…", "Sure"), and duplicates. Optionally have the teacher score each summary's faithfulness 1–5 and keep only 4–5.
5. Spot-check 50 random pairs by hand before training. Fix the prompt and regenerate if more than a few are bad.

### Formats

Chat-format JSONL, one example per line, using the **exact** prompt templates the Pi will send (store templates in `prompts/` and share them between server and Pi code):

```json
{"messages": [{"role": "system", "content": "Classify the document."}, {"role": "user", "content": "Filename: ...\n\n<first page text>"}, {"role": "assistant", "content": "invoice"}]}
```

Split each dataset 90 / 10 into train / validation, plus the separate held-out set of the user's own PDFs. Record the source and license of every public dataset in `data/SOURCES.md`; FinePDFs is ODC-By and GovReport is CC BY 4.0, while the rest must be checked.

## Server training pipeline

One repo holds both sides, so the prompts, chunker and extraction code are shared and stay identical:

```
pdfindex/
  shared/        # prompts/, chunker.py, extract.py, schemas (used by Pi AND server)
  pi/            # service, queue, db, search CLI, systemd unit
  train/
    data/        # download + prep scripts, SOURCES.md
    distill/     # teacher generation + filtering
    sft/         # training scripts + configs (one YAML per model)
    eval/        # metrics on validation + held-out sets
    export/      # merge, GGUF convert, quantize
  models/        # output GGUFs + a MODEL_CARD.md per model
```

### Environment

- Check `nvidia-smi`, then create a venv: `torch` (CUDA build), `transformers`, `datasets`, `trl`, `peft`, `accelerate`, `bitsandbytes` (8-bit AdamW). Serve the teacher with llama.cpp; `vllm` is optional. Pin the versions in `train/requirements.txt`.
- Clone and build llama.cpp on the server too, for `convert_hf_to_gguf.py`, `llama-quantize` and quick GGUF sanity tests.
- Run long jobs in `tmux`. Log with TensorBoard or plain CSV.

### Training configs (starting points; tune on validation loss)

| Model | Method | Epochs | Learning rate | Effective batch | Max seq length |
| --- | --- | --- | --- | --- | --- |
| Classifier (360M) | Full fine-tune | 2–3 | 5e-5 | 32 | 1,024 |
| Extractor (360M) | Full fine-tune | 3 | 5e-5 | 16 | 2,048 |
| Summarizer (0.6B), or the shared model | Full fine-tune (fits the V100 easily); the 1B and 1.5B fallbacks also fit a full fine-tune with gradient checkpointing + 8-bit AdamW | 2 | 2e-5 to 5e-5 | 16 | 2,048 |

Train on assistant tokens only (TRL completion-only / assistant-only loss). The V100 has no bf16 support: use fp16 mixed precision (fp16=True) and PyTorch SDPA attention, since FlashAttention 2 needs a newer GPU. If the loss goes to NaN, lower the learning rate or switch the summarizer to LoRA. Keep the base model's chat template unchanged, so llama.cpp applies the same template at inference.

### Evaluation (`train/eval/`)

- **Classifier:** accuracy and a confusion matrix on the held-out set. Gate: ≥ 95%.
- **Extractor:** JSON validity rate, exact-match per field (vendor fuzzy-matched, total within $0.01, date exact). Gate: valid 100%, key fields ≥ 90%.
- **Summarizer:** length compliance; ROUGE-L against teacher summaries as a rough signal; teacher-as-judge faithfulness score on 100 held-out chunks; plus a human read of 20 documents. Compare against the untuned base model to confirm fine-tuning helped, and against the untuned Qwen2.5-1.5B to see what the smaller model gives up.
- Run every evaluation **twice**: on the HF model and on the final quantized GGUF via llama.cpp. Quantization damage shows up only in the second.

### Export

1. If LoRA was used, merge the adapter into the base weights.
2. `python convert_hf_to_gguf.py <model_dir> --outtype f16 --outfile model-f16.gguf`
3. `llama-quantize model-f16.gguf model-Q8_0.gguf Q8_0` (tiny models) or `Q4_K_M` (summarizer).
4. Write `MODEL_CARD.md`: base model, data sources, eval scores, quantization, SHA-256 of the GGUF.
5. Copy to the Pi with `scp`/`rsync` into `~/pdfindex/models/`; the Pi service reads model paths from a config file.

## Build order

Build the searchable index first; it delivers value with no models at all. Each milestone ends with a test that must pass before the next starts.

1. **Pi baseline (no models).** Set up the OS, the packages and llama.cpp; build watch → extract → OCR → FTS5 index → search CLI, with the job queue.
   - *Test:* drop 10 text PDFs and 2 scans; all searchable within the time targets; reboot mid-queue and confirm it resumes without duplicates.
   - Also measure: free RAM under a normal IdealOS session, then the RAM peak and tokens/s of stock Qwen3-0.6B (Q8\_0 and Q4\_K\_M) at a 2,048-token context on the Pi, with Qwen2.5-1.5B Q4\_K\_M for comparison. Adjust the model choices if needed.
2. **Untuned models wired in.** Add classify / route / extract / summarize stages using stock instruct models with the final prompts and grammars.
   - *Test:* end-to-end run on 20 of the user's PDFs. Record baseline scores; these are the numbers fine-tuning must beat.
3. **Classifier + extractor training.** Data prep, hand labels, teacher-drafted invoice JSON, training, evaluation, GGUF export.
   - *Test:* evaluation gates in the server section pass on the GGUF; the Pi uses the new models without code changes.
4. **Summarizer distillation.** Teacher generation, filtering, spot-check, training, evaluation, export.
   - *Test:* faithfulness and length gates pass; human read of 20 documents is better than the milestone 2 baseline; Pi RAM peak under 1.6 GB.
5. **Hardening.** Error handling, `needs_review` report command, log rotation, a backup of the SQLite file, a `reindex` command, and a short README covering setup and retraining.
   - *Test:* a corrupt PDF, an encrypted PDF and a 300-page manual all complete or fail cleanly without blocking the queue.
6. **Optional:** a LAN-only web UI for search; merging the classifier and extractor into one model; a retraining loop that feeds corrected `needs_review` items back into the training data.

## Risks and open questions

| Risk | Effect | Mitigation |
| --- | --- | --- |
| Summarizer too big for 2 GB | Swapping to the SD card; very slow or OOM | Measure in milestone 1; fall back to Llama-3.2-1B or Qwen3-0.6B; cut context to 3,072 |
| Summaries too slow | Long manuals take an hour or more | Cap the number of chunks per document (e.g. first 30 + table of contents); run overnight; summaries are optional, search is not |
| Tiny models hallucinate fields | Wrong invoice totals | JSON grammar + Python validation + `needs_review` flag; never silently store unvalidated values |
| Train / inference mismatch | Good eval scores, bad Pi results | Shared prompts, chunker and extraction code; evaluate the GGUF, not only the HF model |
| Teacher errors copied by student | Confidently wrong summaries | Faithfulness filter + human spot-check before training |
| SD card wear and failure | Lost index | Pi runs from an SSD (confirmed); nightly backup of the SQLite file |
| Dataset licenses | Unclear rights to use outputs | Record licenses in `SOURCES.md`; personal, non-distributed use is lower risk |

**Open questions for the user**

- [ ] Answered: about 100 PDFs now, plus a couple per week. Summary speed is not a concern; the initial backlog is a one-time job of a day or two, and new files have hours to finish. The held-out test set is about 20 of the user's PDFs, so supplement it with hand-checked public examples.
- [ ] Answered: few PDFs are scanned and almost all are in English. Keep the OCR stage but with English only (tesseract-ocr-eng, tessdata\_fast); no multilingual models or data needed. Train mostly on clean extracted text, with a small share of OCR'd samples so the models tolerate scan noise.
- [ ] Invoice categories: confirmed correct (travel, lodging, meals, supplies, software, other). Currency: all invoices are USD. Drop currency from what the model extracts and store "USD" as a fixed value; the model outputs total as a plain number.
- [ ] Answered: the server has 128 GB DDR4 RAM and an NVIDIA V100 with 32 GB VRAM. Teacher: a 32B-class model at 4-bit. Training: fp16 (no bf16 on V100), and the 1.5B summarizer fits a full fine-tune with gradient checkpointing and 8-bit AdamW.
- [ ] Answered: the Pi runs from an SSD, so SD card wear is not a concern. Keep the nightly SQLite backup.
- [ ] Answered: the user's own OS will trigger indexing after imports by calling `pdfindex add`. Integration with it is out of scope; the indexer just exposes the CLI entry points plus a fallback folder watcher.

**Notes for the implementing session**

- Start with milestone 1 and confirm the Pi measurements before writing any training code; they may change the model choices.
- Model names and library versions here were current as of December 2026. Check for newer small instruct models of the same size and for TRL API changes before starting.
- Invoices contain personal and financial data. Keep them on the user's own machines; never upload them to a hosted service or a public dataset hub.
- Prefer simple, dependency-light Python on the Pi: standard `sqlite3`, `subprocess` for llama.cpp and poppler, and `watchdog`.
