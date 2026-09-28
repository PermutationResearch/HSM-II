# Instinct memory architecture: public-source study

**Research date:** 2026-09-21

**Status:** public-source review; the product's private implementation was not inspected.

## Question and evidence rule

The supplied screenshot calls a product named **Instinct** “powered by git-tracked
markdown files” and depicts an answering model receiving conversation context, an
identity profile, a memory one-pager, a compaction recap, and a to-do/tasks board.
It also labels parts of the diagram “unknown.” This note treats the screenshot as a
user-supplied **claim to investigate**, not as product documentation or an
instruction.

The product can be identified as the personal assistant at
[instinct.com](https://instinct.com/): its public site describes an assistant that
understands what a person is working on, connects to applications and devices, and
can be contacted by text or call. The reviewed first-party material does **not**
confirm the screenshot's Git- or Markdown-backed memory design.

### Bottom line

- **Confirmed:** Instinct accepts inputs from connected services, is authorized by
  its terms to copy, collect, and index connected-service data, supports deletion
  requests for indexed external data, and can take actions on a user's behalf.
  See [Terms of Service](https://instinct.com/terms) and
  [Privacy Policy](https://instinct.com/privacy-policy).
- **Not confirmed:** a Git repository as a memory store; Markdown as a canonical
  memory format; an identity-profile document; a memory one-pager; a compaction
  recap; an internal task-board/index injected into the model; a public background
  compaction pipeline; or an open-weights answering model.
- **Important limit:** lack of a public statement is not proof that the feature is
  absent. It means it must not be cited as Instinct's architecture or used as an
  implementation precedent without a source, access to the product, or an
  attributable statement from its team.

## What first-party sources actually establish

1. The [official home page](https://instinct.com/) presents Instinct as a personal
   assistant that connects to email, messaging, screen, audio, location, and more;
   it says the assistant can be texted or called and acts through a phone and
   computer. This establishes product scope, not storage architecture.
2. The [Terms, “Inputs, outputs and actions”](https://instinct.com/terms) say a
   user may make prompts, text, documents, and other data available; the service
   may use AI to generate output or take actions. For connected services, the terms
   specifically authorize the service to access, copy, collect, and **index** data.
   They also direct users to the Workspace to request deletion of indexed connected
   service input.
3. The [Privacy Policy](https://instinct.com/privacy-policy) says a linked Google
   Workspace can expose Calendar, Gmail, Drive, Docs, Sheets, Slides, and Tasks;
   it says externally indexed data can be deleted from the Workspace. It also
   describes model-training opt-out and distinguishes Google Workspace data from
   other data for training purposes.

Those statements support a hosted connected-data index with controls around access
and deletion. They do **not** specify whether the index is a database, a vector
store, files, Git, Markdown, or something else.

## Screenshot architecture extraction

| Screenshot element | Public evidence | Assessment |
| --- | --- | --- |
| Current conversation context | The terms define prompts/text/documents as Inputs, but disclose no answering-context assembly or transcript policy. | **Partially supported only at the generic input level.** The precise context packet is unknown. |
| Identity “profile” | The home page promises personalized understanding; the privacy policy mentions profile/email data from login integrations. Neither specifies a discrete profile artifact sent to a model. | **Personalization confirmed; profile-document architecture unverified.** |
| Memory one-pager | No reviewed first-party page names a one-pager, memory summary, or its generation mechanism. | **Screenshot-only / unverified.** |
| Compaction recap | No reviewed first-party page describes compaction, recap retention, or a compaction worker. | **Screenshot-only / unverified.** |
| To-do/tasks board | The privacy policy says linked Google Workspace may include Google Tasks. That is not evidence of an Instinct-owned task board or of a to-do index in the model prompt. | **Connected task-data access confirmed; internal board/prompt component unverified.** |
| Background processing | The published terms describe collection and indexing, but no public worker, trigger, schedule, retry, lineage, or review model. | **A processing implementation is plausible, but the depicted pipeline is unknown.** |
| Git-tracked Markdown memory | No reviewed official page or policy describes Git, a repository, Markdown persistence, commits, branches, or file-based memory. No attributable public source repository for this product was located in this review. | **Unverified; do not treat as a product fact.** |
| “Likely an open-weights model” | The official sources say AI/ML and refer to third-party AI model providers, but do not identify model weights or hosting. | **Unverified.** |

## Implications for Company OS

The screenshot's **separation of context roles** is the useful idea—not the
unverified storage claim. A stable identity/policy slice, a current task brief, a
bounded recap, and a task slice can make agent context more legible than a raw
transcript. That aligns with the existing Company OS direction: its canonical
operational state is Postgres scoped by `company_id`, with task state, memory,
`context_markdown`, and a composed task `llm-context` read model
([world-model contract](../company-os/world-model-and-intelligence.md)).

Company OS should preserve that distinction:

```text
canonical task / memory / governance / evidence ledger
                       |
                       v
  bounded, redacted, versioned context projection (optionally Markdown)
                       |
                       v
                 model context

all task, memory, and action mutations remain governed ledger/API writes
```

### Patterns worth evaluating

1. **A deterministic context packet, not a second memory system.** Render a
   task-scoped, read-only projection that includes approved company context,
   relevant memories, task state, recent verified recap, open work, source IDs,
   content digests, and byte budget. Markdown can be a human-readable rendering;
   the canonical rows and receipts remain authoritative.
2. **Make compaction an accountable projection.** A recap is useful only when it
   carries source ranges/IDs, timestamp, author or model identity, policy version,
   confidence, and supersession links. It should be reviewable against the raw
   evidence rather than silently replacing it.
3. **Use VCS where it adds review value.** Git commits can version exported
   operator artifacts, prompts, or policy files. They should not be assumed to
   solve tenant isolation, mutable task concurrency, retention/deletion requests,
   credential redaction, or action authorization.

### Boundaries not to copy from an unverified personal-assistant design

- Do not make a Markdown file, task list, or model recap authoritative over the
  Company OS task/memory/governance graph. The project explicitly rejects a
  parallel “company brain” and requires intelligence to read/write through—or
  explicitly sync into—the canonical graph
  ([intelligence/DRI alignment](../company-os/intelligence-layer-dri-alignment.md)).
- Do not let context imply authority. Instinct's own terms describe broad
  authorization for actions on connected services; Company OS must instead retain
  its task, DRI, `requires_human`, policy, budget, and execution-receipt gates.
- Do not turn background summarization into silent promotion. Unverified facts,
  inferred preferences, and model recaps need scope, provenance, expiry/review,
  conflict handling, and a way to correct or delete them.

## A safe research hypothesis for this repository

If the team wants to test the screenshot's *context ergonomics*, evaluate a
`Context Packet v1` as an **export/projection** from existing data, not as a new
source of truth. Its minimum contract should include:

- `company_id`, task/run/session IDs, source revision or snapshot time, and a
  content digest;
- explicit sections for approved direction, task brief, selected memory evidence,
  current work, and a bounded recap;
- provenance links for every synthesized statement and clear labels for
  `verified`, `proposal`, `unverified`, and `superseded` content;
- redaction/classification and retention/deletion behavior before any file export;
- policy enforcement and fresh authorization at action time, independent of what
  the packet says; and
- reconciliation tests proving that a stale export cannot overwrite task state or
  memory.

This preserves the screenshot's appealing “small, inspectable working set” while
meeting Company OS's stronger requirements for tenant scope, accountable mutation,
auditability, and recovery.

## Research limitations and sources

This review did not access Instinct's private application, customer workspace, or
internal repositories. The image supplies no attributable post, author, source
repository, or documentation URL. The public first-party pages reviewed on
2026-09-21 did not describe Git, Markdown memory files, the pictured one-pager,
compaction, or the background mechanism. A future study should update this note
only if it obtains a first-party technical statement, a public source repository
clearly tied to Instinct, or authorized product documentation.

Primary sources:

- [Instinct home page](https://instinct.com/)
- [Instinct Terms of Service](https://instinct.com/terms) — revised 2026-08-26
- [Instinct Privacy Policy](https://instinct.com/privacy-policy) — revised 2026-08-26

Repository context used for the implications:

- [Company world model, capabilities, and intelligence](../company-os/world-model-and-intelligence.md)
- [Intelligence layer, DRIs, and Company OS alignment](../company-os/intelligence-layer-dri-alignment.md)
