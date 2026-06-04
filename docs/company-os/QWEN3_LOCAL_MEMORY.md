# Qwen3 local memory stack (LM Studio / Ollama)

Matches the recommended trio:

| Role | Model | Notes |
|------|--------|--------|
| Chat | **Huihui Qwen3.5-4B PMRA** GGUF (~2GB) | Operator chat / execute-worker |
| Embedding | **Qwen3-Embedding-0.6B** (Q8) | Company memory hybrid search |
| Reranking | **Qwen3-Reranker-0.6B** (Q8) | Top-k rerank after FTS+vector fusion |

## LM Studio (image setup)

1. Load all three models in LM Studio (Chat / Embedding / Reranking slots).
2. Start the **local server** (default `http://127.0.0.1:1234`).
3. In repo `.env`:

```bash
# Chat — point operator tools at LM Studio OpenAI API or use Ollama with the same weights
HSM_EMBED_BACKEND=openai
HSM_OLLAMA_EMBED_URL=http://127.0.0.1:1234/v1
HSM_EMBED_MODEL=text-embedding-qwen3-embedding-0.6b   # use the id shown in LM Studio
HSM_EMBED_DIM=768

# Rerank bridge (HSM format) → llama.cpp rerank on LM Studio
HSM_MEMORY_RERANK_URL=http://127.0.0.1:8765/rerank
HSM_MEMORY_RERANK_LLAMACPP_URL=http://127.0.0.1:1234/v1/rerank
```

4. Start the bridge (in another terminal):

```bash
python3 scripts/memory-rerank-bridge.py
```

`bash scripts/company-os-up.sh` can start the bridge automatically when `HSM_MEMORY_RERANK_BRIDGE=1`.

## Ollama (same models, single daemon)

```bash
bash scripts/ollama-pull-chat-model.sh
ollama pull qwen3-embedding:0.6b
bash scripts/ollama-pull-chat-model.sh   # Huihui PMRA GGUF
```

```bash
HSM_EMBED_MODEL=qwen3-embedding:0.6b
HSM_EMBED_DIM=768
HSM_AGENT_CHAT_MODEL=<explicit-installed-local-model>
OLLAMA_MODEL=<explicit-installed-local-model>
HSM_MEMORY_RERANK_URL=http://127.0.0.1:8765/rerank
```

Run a **llama-server** with `Qwen3-Reranker-0.6B` on port 1234, or use LM Studio for rerank only and keep Ollama for chat+embed.

## Why `HSM_EMBED_DIM=768`

Postgres `memory_chunks.embedding_vec` is `vector(768)`. Qwen3-Embedding defaults to 1024-d; HSM truncates to 768 (MRL-safe) before storage.

## Fallback without rerank

Omit `HSM_MEMORY_RERANK_URL` — hybrid search still uses FTS + vector + recency (RRF). Rerank only refines the top fused list when `q=` is set.
