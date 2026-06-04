# Ollama agent-chat (Gemma 4 E4B)

**Use the unified harness only:** **`config/COMPANY_OS_HARNESS.md`** → `bash scripts/company-os-harness.sh`

`scripts/company-os-ollama-eval-up.sh` is an alias for the same script.

Env details: **`config/qwen3-ollama.env`**. Profile implementation: **`scripts/lib/company-os-unified-harness.sh`**.

Install chat model:

```bash
bash scripts/ollama-pull-chat-model.sh
bash scripts/ollama-pull-chat-model.sh --remove-legacy   # optional: remove old PMRA / qwen3.5:4b tags
```

There is no default Ollama chat tag. Set `OLLAMA_MODEL` to an installed local model before enabling the optional Ollama lane.
