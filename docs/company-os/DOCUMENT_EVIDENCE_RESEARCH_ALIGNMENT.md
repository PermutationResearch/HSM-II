# Document Evidence Research Alignment

This note records the June 2026 research basis for the Company OS workspace file evidence workbench.

## 2026 Sources

- MADP: A Multi-Agent Pipeline for Sustainable Document Processing with Human-in-the-Loop, arXiv:2605.17159.
- Workspace-Bench 1.0: Benchmarking AI Agents on Workspace Tasks with Large-Scale File Dependencies, arXiv:2605.03596.
- SoK: Agentic Retrieval-Augmented Generation (RAG): Taxonomy, Architectures, Evaluation, and Research Directions, arXiv:2603.07379.

## Product Implications

- Treat document processing as a staged agent lane: classification, splitting, parsing, extraction, and validation.
- Preserve claim-level provenance: source path, parser/OCR engine, extracted span, confidence, reviewer verdict, and downstream output target.
- Keep low-confidence or high-impact fields behind human-in-the-loop review before database writes or customer-facing responses.
- Evaluate agent runs against workspace-level dependencies, not isolated file snippets, because real tasks require cross-file retrieval and adaptive reasoning.
- Keep agentic RAG loops observable: retrieval state, tool calls, memory writes, and final claims need audit evidence to control hallucination, memory poisoning, and cascading tool errors.

## Implemented Slice

`/workspace/files` now exposes a document evidence workbench with:

- A five-stage document agent lane matching the MADP architecture.
- Extraction and validation tabs that show parser status, source/citation readiness, confidence state, and human verdict requirements.
- A `company_os.document_evidence_provenance.v1` UI contract for future persistence.
- Customer evidence pack and agent evidence review panels so files touched, parsed, cited, or generated during a run can become TRL/customer evidence.

The current slice is UI/contract-level. Persistence for provenance records, customer evidence folders, and write-gate approvals remains the next backend slice.
