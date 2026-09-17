# Audit de release plateforme agentique — Company OS / HSM-II

- Date : 2026-09-16 · Rôle : Principal DevOps/SRE + Chief Platform Engineer · Mode : lecture seule (aucun fichier, bead ni ligne DB modifié)
- Worktree : `/Users/cno/hyper-stigmergic-morphogenesisII` · branche `fix/company-os-fixture-isolation` · HEAD `d5ae0968` · **602 entrées sales** · **86 commits devant `origin/main`** (dernier push 2026-08-29)
- Disque : 8.8 GiB libres (< plancher 24 GiB de `scripts/cargo-reliable.sh`) → **tests Rust non exécutés dans cette session**
- Méthode : traçage statique des chemins d'exécution (7 explorations lecture seule + recoupement manuel), lecture du dernier run du gate (`runs/market-readiness/20260916T174437Z`), sondes `SELECT` sur la DB partagée `hsm_company_os`. Étiquettes : **OBS** (observé dans le code/ledger), **HYP** (hypothèse), **NF** (non trouvé).

## 1. Verdict : **NO-GO**

NO-GO pour toute release publique/hébergée/payante, et NO-GO pour l'Alpha privée attendue (ADR 0002) tant que S0-1, S0-2, S1-3, S1-4, S1-6 ne sont pas fermés sur un candidat propre et committé. Déclencheurs automatiques de NO-GO présents : S0 ouverts, rollback non prouvé, evals cœur absents en CI, outil à effet de bord (`bash`) sans gate, self-improve pouvant muter les prompts de prod sans humain.

## 2. Carte du système tel qu'il est vraiment

| Couche | Réalité observée |
|---|---|
| Ingestion | Binaire `hsm_console` (Cargo.toml:6) monte `company_os::router()`. Auth = **un bearer transport global** `HSM_COMPANY_API_BEARER_TOKEN` valable pour tous les tenants (http_ops.rs:88-141) + token principal **optionnel par company** (work_package_governance.rs:773-830 : sans token et sans politique `principal_token_required`, l'acteur = claim auto-déclaré). WAF/quotas HTTP : NF côté Company OS (le limiteur `src/auth.rs` ne sert que le binaire legacy `teamd`). Console Next.js (`web/company-console`) appelle `/runtime/v1/chat/completions`. |
| Orchestration | Boucle = `ProviderTurnExecutor::execute` (crates/hsm-agent-transport/src/executor.rs:685-1123). Pas de routeur déterministe ; le modèle décide, la policy oppose un veto après coup. Délégation parent→enfant unique (subagent_delegation.rs:4-9). Council/débat = `legacy-binaries` uniquement (Cargo.toml:242-243), hors chemin live. Mémoire = Postgres `company_memory_entries` (tsvector, pas d'embeddings sur le chemin agent). |
| Inférence | Client HTTP vers API distantes (OpenAI-compat/OpenRouter/Ollama/Anthropic, src/llm/client.rs:366-483). **Aucun serving local** : `src/llm/engine.rs` est un placeholder qui renvoie `"Generated response for: …"` (0 appelant). Batching/KV-cache/MoE/spéculatif : N/A. Gateway company (`model_gateway.rs`) = kill switch + caps jour/mois + leases capacité, **actifs seulement dans un scope explicite** ; hors scope, tout est no-op « by design » (model_gateway.rs:187-195). |
| Outils | Registre `src/tools/*` (bash, web search, mémoire, MCP). Executor kernel-sandboxé (`services/executor`, seatbelt/Landlock+seccomp, fail-closed) **sans appelant live depuis le worker**. `bash` live = `bash -c` sur l'hôte (voir S0-1). MCP : transport réel + gate de promotion (mcp_registry.rs:2084-2110). |
| Données | Postgres, RLS **désactivé sur 15 tables cœur** (migrations/20260615120000__disable_rls_until_guc_rollout.sql : tasks, company_memory_entries, governance_events, spend_events, company_credentials…) ; scoping par `WHERE company_id` applicatif. Ledgers append-only. Rédaction de secrets ciblée (work_package_governance.rs:267-297), pas de scrubbing global des `tracing::*`. |
| Contrôle | Feature flags `src/flags` = démo uniquement (0 enregistrement live). Canary d'extension (`extension_rollout.rs`) défini, 0 appelant. Kill switch LLM manuel par company. Pas de k8s/helm/terraform ; `deploy/company-os/fly.toml` + `railway.toml` (console seule) + compose. |
| Boucles | Self-improvement (`self_improvement.rs`), ratchet (`quality_ratchet.rs`), gates de promotion, trace2skill (bien gaté), meta-harness CI (fixtures absentes), scheduler d'evals manuel. |

## 3. Capacités réelles vs proclamées

| Capacité | Statut | Preuve |
|---|---|---|
| Raisonnement multi-étapes | Implémentée | executor.rs:708 boucle ≤32 appels modèle |
| Tool calling **parallèle** | **Absente** | executor.rs:857-1116 : `for call in calls { .await }` séquentiel, aucun `join_all` |
| Web search + browse | Partielle | Live par défaut = scrape HTML DuckDuckGo (src/tools/web_search.rs:18-40) ; SearXNG optionnel ; pipeline `web.run` multi-vertical construit mais **inerte sans `HSM_WEB_RUN_ENDPOINT`** (web_run_api.rs:58-71) ; Firecrawl sans clé |
| Recherche X/social + threads | **Absente** | aucun code X/Twitter dans `src/`/`crates/` |
| Exécution de code isolée | Partielle | Executor sandboxé réel et fail-closed (kernel-sandbox.ts:276-347) mais `GovernedCodeModeSession` **0 appelant** hors tests ; le `bash` réellement exposé tourne sur l'hôte (S0-1) |
| RAG / collections | Partielle | Mémoire = `to_tsvector`/`ILIKE` (company_memory.rs:436-499) ; index vectoriels (`embedding_index.rs`, `hnsw_index.rs`) **injoignables** depuis un outil agent ; sémantique seulement via l'outil MCP `private_corpus_search` |
| MCP / outils tiers | Implémentée | mcp_transport.rs (stdio env-cleared + HTTP borné), promotion obligatoire avant exécution ; `inputSchema` **non validé** avant dispatch |
| Vision / génération d'images | **Absente** | `Attachment::Image` 0 appelant ; aucun endpoint images |
| Structured output | Partielle | `outputSchema` MCP validé (registry.rs:1575-1630) ; args d'outils validés ad hoc ; réponse finale jamais validée par schéma |
| Multi-agent + synthèse | Partielle | délégation 1→1 avec rôles, profondeur/budget bornés ; **aucune synthèse ni arbitrage** ; council = legacy |
| Mémoire de conversation | Implémentée | `DurableTurnCursor`, compaction (agent_transport_adapter.rs:1616-1665) |
| Citations traçables | Partielle | web_search_wire.rs:140-218 vérifie la présence de références par vertical, pas la réalité de l'URL ; inerte sans config |
| Streaming des tool calls | Partielle | log d'événements durable complet (`execution_log.rs`) ; SSE public **métadonnées seulement** (trace_stream.rs:1-7) |
| Modes de raisonnement | **Absente (live)** | `reasoning_effort` existe dans hsm-agent-provider-http/responses.rs, **0 appelant** dans `src/` |
| Dégradation gracieuse | Partielle | SearXNG→DDG ; fallback = ordre de providers seulement ; pas de modèle moins cher, ni cache sémantique, ni 503 contrôlé (épuisement de lease = `Err` brut) |
| Claims README à démentir | — | « 60+ tools », « Rate limiting per-key », « JWT 24h/Argon2 » (README.md:383,431-433) : le limiteur/JWT vivent dans `src/auth.rs`, wirés **uniquement** dans `teamd`/`api::mod` legacy ; « Automatic Repair » : voir §6 |

## 4. Comment il décide

- **Direct vs outil** : uniquement `response.tool_calls.is_empty()` (executor.rs:813). Aucune règle déterministe amont ; aucun score de confiance ; **aucun critique/juge dans le tour** (la branche finale retourne directement le message).
- **Choix d'outil, ordre, arrêt** : le modèle ; exécution strictement séquentielle ; arrêt = pas de tool_call, ou plafonds : 32 appels modèle, 64 tool calls/réponse, 1 MiB de prompt, timeout tour `HSM_OPERATOR_WORKER_TIMEOUT_SEC` (60-3600 s, défaut 300 s ; runtime_policy.rs:1-6) via `tokio::select!` (http_companies.rs:5019-5029).
- **Budget durable** : dimensions requests/attempts/tool_calls/tokens/wall/spend en Postgres, fail-closed au dépassement (guardrail_contract.rs:590-712). **Mais la couche plateforme par défaut est un plafond de compatibilité** : `spend_cents: 100_000_000` (1 M$), `tokens: 8.7 M`, `tool_calls: 2048`, `tool_policy: {"*": Allow}` (effective_guardrails.rs:45-58). Sans couche company plus stricte, le budget est nominal.
- **Dernier mot** : la policy d'outil (`tool_decision_from_contract`) après proposition du modèle ; une disposition `Prompt` **avorte le tour** au lieu de le mettre en pause (executor.rs:944-967) — l'approbation humaine est hors bande via le ledger `approvals` et un nouveau tour.
- **Boucle d'outils** : `ToolLoopGuard` (tool_loop.rs:22-95) : 3 appels identiques / 2 échecs répétés / cycles → abort dur du tour.
- **Irréversible** : classification d'effets (`src/tools/mod.rs:405-445`) et Deontic engine avec `permit_code` par défaut (registry.rs:435-460) ; MCP `confirm=true` est posé **par le modèle** (client.ts:19-21 l'admet, mode `bound` exige un `approval_id` vérifié serveur) ; email = propose → vérificateur humain ; **`bash`/`code_execution` : aucun gate humain**.
- **Multi-agent** : pas de conflit à arbitrer car pas de synthèse ; l'enfant retourne un résultat au parent.
- **Incertitude/jailbreak/danger** : policy de clarification en prompt (http_worker.rs:3258-3267) ; sur le chemin worker, **aucune fence** des résultats d'outils (agent_transport_adapter.rs:1119-1125 injecte `content` brut) ; côté Console, classifieur **fail-open par défaut** (`chat-safety-policy.ts:23-24,286-294`), `HSM_STRICT_SECURITY_MODE` commenté (.env.example:539).

## 5. Comment il détecte ses erreurs

| Mécanisme | État | Preuve |
|---|---|---|
| Tests unitaires Rust | Non exécutés ici (disque) ; 4 `#[ignore]` légitimes | gate `rust-library-check` PASS (cargo check seulement) |
| Tests Console | 454/470 rapportés, 16 live skip ; gate `console-tests` PASS | GTM_SHIP_REVIEW §2 ; `console-lint` FAIL (31 erreurs anti-slop) |
| Gates de readiness | **5 PASS / 14 FAIL** sur 19 | `runs/market-readiness/20260916T174437Z/summary.jsonl` |
| CI GitHub | **Morte depuis 2026-08-05** (blocage facturation, 0 step exécuté) ; pas de CODEOWNERS ni config de required checks | mémoire projet + audit workflows |
| Eval gate CI | Workflow `meta-harness.yml` lit `.ci/eval-cache` : **le répertoire n'existe pas et n'est pas tracké** | `.ci` absent ; `git ls-files .ci` vide |
| SAST / secret scan / signature | NF (seul `security-review.yml` = revue IA) ; SBOM oui (company-os-image.yml:72) ; cosign NF | audit workflows |
| Supply chain | 29 avis cargo exceptés, **tous expirant 2026-10-15** (rsa Marvin, rustls, quinn-proto, h2, protobuf, pyo3) | evidence/supply-chain/2026-09-16…json |
| Traces OTel | Spans réels outils/LLM/policy (lh_trace.rs ; registry.rs:2696-3926 ; client.rs:1135,1378) mais `correlation_id=None` aux deux appels ; **pas de `traceparent`/`x-request-id`** Console→Rust | grep = 0 hit |
| Métriques | `MetricsRegistry` (llm/tool/http/failures) **0 incrément** ; `AlertManager::send_alert` **0 appel** ; `LlmHealthCheck` défini, jamais enregistré | observability.rs:19-116, 230-255, 339-395 |
| Validation de schémas | args outils ad hoc ; `outputSchema` MCP validé ; modèle observé ≠ modèle lié → refus (host_model_binding.rs:243-256) | — |
| Détecteurs | tool-loop ✔ ; coût journalier ✔ (gateway seulement) ; token explosion / latence / error-rate / fan-out global / hallucination / citation inventée : **NF** | — |
| Corrélation échec↔version | `EffectivePromptReceipt` SHA-256 + `model_id` par run (prompt_receipts.rs:112-163) sur le chemin agent-chat ; params de décodage non enregistrés ; rien sur `/runtime/v1/chat/completions` | — |
| Ledger vs tests verts | `company_run_quality_verdicts` = **0 ligne**, `company_command_execution_receipts` = **0 ligne**, `llm_gateway_events` = **0 ligne sur 7 jours** (2 696 au total), `company_eval_runs` = 13 lignes pour 4 companies sur 139 | sondes SELECT 2026-09-16 |

## 6. Self-heal (present / manquant / dangereux)

| Mécanisme | Classe | Preuve / note |
|---|---|---|
| `/api/company/health` | automatique **risqué** | Toujours HTTP 200 même `postgres_ok:false` (http_companies.rs:192-216) ; compose/fly ne lisent que le statut → un pod cassé reste « healthy » |
| `/ready` (DB ping + disque) | automatique sûr, étroit | observability.rs:439-478 ; provider LLM jamais sondé |
| Reclaim de leases | automatique sûr… **aveugle** | Scan `automation_tick` exige `worker_lease_generation IS NOT NULL AND worker_lease_expires_at <= NOW()` (http_ops.rs:3318-3346) et `NATIVE_WORKER_RECLAIM_SQL` idem (http_worker.rs:275-289) → les **57 runs `running` à lease NULL (le plus ancien 2026-04-15)** sont invisibles pour toujours ; `company_reconcile_stale_canonical_running_agent_runs` n'a que des appelants de test |
| Dead-letter borné | automatique sûr | http_ops.rs:3511-3656 |
| Retries | automatique risqué | backoff exponentiel **sans jitter** (step_policy.rs:307-390 ; 0 hit `jitter`) ; chaque retry réacquiert une lease et refacture `provider_attempts` |
| Circuit breaker LLM | **cosmétique sur le chat** | état par instance `LlmClient`, et `openai_v1.rs:535` fait `LlmClient::new()` **par requête** → breaker et sémaphore repartent à zéro ; pas d'état half-open |
| Fallback chain | partiel | ordre de providers seulement ; pas de modèle moins cher, cache sémantique, réponse dégradée ni 503 contrôlé |
| Supervision process | automatique sûr (serveur) / manuel (dev) | worker_supervisor.rs:576-631 ; `company-os-up.sh:1415-1494` seulement en foreground humain ; compose `unless-stopped` |
| Autoscaling / bulkhead / pools GPU | **absent** | fly scale-to-zero uniquement |
| Rollback automatique sur SLO/eval | **absent** | `POST /admission-control/overrides/rollback` manuel ; `check_auto_rollback` des flags = démo ; ratchet empêche une promotion, ne révoque rien |
| Canary auto promote/abort | **absent** | `extension_rollout.rs` 0 appelant hors tests ; « canary » de `control_liveness.rs` = sondes d'authz négatives, pas un canary de déploiement |
| Kill switch LLM | manuel | et **contourné** par le chat Console (S1-3) |
| Playbooks exécutables | manuel, diagnostic seul | `company-os-native-doctor.mjs`, `shared-tree-doctor.mjs` ; aucun `docs/**/runbooks` |
| Self-heal CI / auto-merge | absent (bien) | 0 hit |

Verdict §6 : detect partiel, classify partiel, contain quasi absent, recover manuel, learn (lessons.md) manuel. Ce n'est pas du self-heal, c'est de la supervision de process plus des sondes qui ne peuvent pas échouer.

## 7. Self-improve (present / manquant / dangereux)

| Étape | Classe | Preuve |
|---|---|---|
| Collecte d'échecs | auto sûr | `run_failure_events` (712 lignes), `classify_failure` (self_improvement.rs:162) ; pas de thumbs/juge ingérés ici |
| Proposition | auto sûr | LLM `synthesize_patch` + template fallback (self_improvement.rs:273-444) ; `auto_apply_eligible=true` pour `prompt_instruction`, `tool_description`, `skill_markdown` (:400-403) — **163/163 propositions en base sont eligible** |
| Replay/eval | auto sûr | 3 étages (récurrence, pack de replay, effet candidat) tous requis (:1140-1428) ; 155 `replay_failed` / 8 passés |
| **Apply** | **auto RISQUÉ** | Daemon `apply_proposal_core(..., SELF_IMPROVEMENT_DAEMON, false, None)` (:2966-2986) **saute l'authentification de principal** (branche `http_headers.is_some()` :1610). Gaté par `HSM_SELF_IMPROVEMENT_AUTONOMOUS_APPLY` (défaut false, :2733) — **absent de toute config trackée**, et pourtant le ledger montre **6 patches appliqués par `self_improvement_daemon` (origin=system)** entre le 19 et le 26 août 2026, cibles `skill_markdown`. `self_improvement_proposals` n'a **aucune colonne d'approbateur**. |
| Anti-régression | partiel | Ratchet (`quality_ratchet.rs`) est précondition de la promotion d'`improvement_runs` (http_ops.rs:5179-5227) mais **post-hoc** pour l'auto-apply : vérifié à `effectiveness_sweep` ≤24 h après mise en prod ; un ratchet en échec n'annule rien (`record_unresolved_class`, :3097-3106). Les 6 vérifications enregistrées lisent `post_rate_7d: 0.0` contre `ratchet_bound: 0.0` — preuve vacuité/ambiguë, pas preuve d'efficacité. |
| Injection en prod | auto risqué | `LearnedEvidenceInjection` (:2564-2640, flag défaut off) injecte les propositions appliquées dans les prompts worker → boucle fermée échec→LLM→replay→apply daemon→prompt sans humain si deux flags sont posés |
| Adoption de modèle | mostly sûr | parité fail-closed (model_governance.rs:236-269) ; **`force` sans contrôle de rôle** (:407-442) ; `adopted_by` = texte client (retour de `revalidate_mutation_admission_tx` jeté, :390-396) |
| trace2skill / promotion de skill | sûr | 3 succès distincts + eval de régression épinglée + vérificateur distinct owner/admin (trace_skill_promotion.rs:894-1256) ; conforme au contrat documenté |
| Dream/consolidation mémoire | auto, non gaté | `dream_routing_tick` écrit des résumés statistiques en mémoire company sans revue (intelligence_operator.rs:142-249) |
| Fine-tune / RL / DPO | absent (hors bande) | `src/sft`, `src/gepa` exportent des traces ; rien n'applique de poids |
| Versionnage immuable | sûr | hash de dataset d'eval, `content_sha256` des skills, receipt de prompt ; params de décodage non versionnés |
| Calendrier d'evals | cassé | pre-merge = workflow sans fixtures + CI morte ; nightly idem ; `eval_scheduler.sh` cron manuel « ne pas installer automatiquement » ; pré/post-deploy : NF |
| Shadow / A-B | présent, honnête | bras treatment/control par run (:2592) |
| Postmortem→CI | manuel | `tasks/lessons.md` ; aucun mécanisme |

## 8. Findings S0→S4

**S0-1 — Exécution de code hors sandbox par le worker natif.** `scripts/company-os-up.sh:587` exporte `HSM_DOCKER_BASH=0` par défaut (« avoid docker-wrapped bash in worker runs ») → `BashTool` (registre src/tools/mod.rs:1239) → `host_bash_command` → `bash -c <commande du modèle>` avec `BashHostIsolate::None` (src/harness/posix_sandbox.rs:32-45 ; `HSM_BASH_ISOLATE` posé nulle part). Politique plateforme `"*": Allow` (effective_guardrails.rs:58), classe `code_execution` permise par défaut (registry.rs:444), résultats d'outils injectés sans fence (agent_transport_adapter.rs:1119-1125). **Repro** : un résultat web injecté demandant `bash` → commande exécutée avec l'env minimal mais le FS et le réseau de l'hôte. Dans l'image Docker c'est le conteneur `api` (non-root, **sans `read_only`/`cap_drop`/limites**). Atténuant : dispatch non-attendu refusé sans modèle adopté (2 companies sur 139). **Fix** : `HSM_DOCKER_BASH=1` + `--network none` par défaut, ou router `bash` vers `services/executor` (seatbelt/Landlock, déjà fail-closed) ; `code_execution` → disposition `Prompt` + approbation serveur ; fence des résultats d'outils.

**S0-2 — Rollback non prouvé et candidat non reproductible.** 429 migrations forward-only (aucune down), ledgers append-only, aucun script/drill de rollback (seul `POSTGRES_PITR_PLAN.md`, drill non évidencé), release = 602 fichiers sales + 86 commits non poussés ; ADR 0002/0003, SLO, OPERATIONAL_OWNERS, supply-chain evidence, RELEASE_CANDIDATE_V1 **tous untracked**. **Fix** : committer/pusher, taguer, exécuter un drill PITR + redeploy du digest précédent et enregistrer la durée.

**S1-3 — Le chat Console contourne le gateway LLM.** `post_company_runtime_chat_completion` (http_companies.rs:219-268) → `chat_completions_authorized_for_company` sans `enter_company_llm_scope` ; `charge_*`/`acquire_*` no-op hors scope (model_gateway.rs:187-195, 252-260, 384-386). Kill switch, caps 25 $/j–250 $/mois, 200 tours/thread, leases : **inertes** ; aucune ligne `llm_gateway_events`/`spend_events` (0 sur 7 j). Le fix vit sur `claude/hopeful-sanderson-07d615` avec un test **jamais exécuté**. **Fix** : merger, exécuter `runtime_chat_gateway` rouge/vert.

**S1-4 — Auto-modification des prompts/skills de prod sans humain.** §7 « Apply » : chemin daemon sans principal, 6 applications réelles au ledger, ratchet post-hoc, pas de colonne d'approbateur. Devient S0 dès que `HSM_SELF_IMPROVEMENT_AUTONOMOUS_APPLY=1`. **Fix** : retirer le chemin `http_headers=None` ou l'astreindre à une approbation `approvals` vérifiée ; ratchet + fenêtre historique **avant** apply ; colonne `approved_by`.

**S1-5 — Isolation tenant optionnelle.** Bearer transport global + principal token optionnel par company + RLS désactivé sur 15 tables cœur (migration 20260615120000, jamais réactivée sur `tasks`) ; probe tenant-isolation 2026-09-15 untracked. **Fix** : `principal_token_required` forcé pour toute company de release ; plan RLS avec GUC ; test A→B automatisé.

**S1-6 — Liveness aveugle, SLO de fraîcheur violé sans alerte.** 57 runs `running` à lease NULL depuis avril (§6) ; objectif `run_settlement_freshness ≤ 15 min` (config/company-os-service-objectives.v1.json, untracked, auto-déclaré « alert not wired »). **Fix** : sweeper `lease IS NULL AND started_at < now()-interval` → settle `error` + receipt ; alerte sur âge max.

**S1-7 — Sûreté de contenu incomplète.** Classifieur fail-open par défaut, sorties worker/skill non filtrées, pas de fence côté worker, `HSM_STRICT_SECURITY_MODE` off, précision non mesurée (B-06). **Fix** : `HSM_CHAT_SAFETY_FAIL_CLOSED=1` en prod, screening des sorties worker, corpus d'injection multilingue avec métriques.

**S1-8 — Pas d'evals cœur ni de CI vivante.** CI morte depuis 2026-08-05 ; `.ci/eval-cache` inexistant ; `fixed-budget-eval-release-matrix` FAIL faute d'artefacts ; 13 `company_eval_runs` pour 139 companies ; juge LLM = modèle de la company (kpi_verifier.py). **Fix** : rétablir la facturation, committer les fixtures, exiger un artefact `hsm.eval_release_matrix.v1` par candidat, juge distinct du modèle jugé.

**S2-9** Breaker/sémaphore par requête sur `/v1/chat/completions` (openai_v1.rs:535) ; pas de jitter ; épuisement de lease = `Err` brut sans 429/503. **S2-10** Health toujours 200 (http_companies.rs:192-216). **S2-11** Sandbox executor sans limite CPU/RAM (linux-sandbox main.rs:739 = `RLIMIT_NOFILE` seul) ; `HSM_EXECUTOR_WORKSPACE_WRITABLE=1` rouvre l'écriture ; conteneurs api/console sans durcissement compose. **S2-12** Observabilité : compteurs morts, `AlertManager` 0 appel, pas de `traceparent`, replay = snapshot figé (`snapshot_service.rs:325-341`, `terminal_outcome:"success"` codé en dur), stack OpenSearch non démarrée, 0 règle d'alerte, 0 dashboard versionné. **S2-13** `inputSchema` MCP non appliqué ; args outils ad hoc. **S2-14** `adopt_model force` sans rôle, `adopted_by` spoofable. **S2-15** Gate mutation-auth régressé (`traces/query` tient le guard central), `dependency-boundaries` FAIL, lint Console 31 erreurs. **S2-16** 29 exceptions cargo expirant le 2026-10-15 sans plan de remédiation.

**S3-17** Volume de code mort trompeur : `LlmEngine`, `LlmHealthCheck`, `credential_broker/vault`, `mcp_host` (crate), `src/flags`, `extension_rollout`, `GovernedCodeModeSession` — chacun 0 appelant live. **S3-18** README : « 60+ tools », « JWT/Argon2/rate limit », « Automatic Repair » non alignés avec le chemin live. **S3-19** Pas de runbooks ; owners = une seule personne pour tous les rôles, sans backup (OPERATIONAL_OWNERS.md, untracked). **S3-20** `web.run`/Firecrawl/SearXNG non configurés → recherche = scrape DDG. **S4-21** Le gate compte 19 étapes, la doc dit 20 ; Playwright non installé fait échouer `workspace-browser-smoke`.

## 9. Plan de release (applicable seulement après fermeture S0/S1)

1. **Candidat** : une branche committée et poussée (fix + gateway fix mergés), tag `v0.1.0-alpha.N`, image ghcr par digest, manifest de release sur arbre propre, gate 19/19 PASS avec `DATABASE_URL` + psql sur PATH.
2. **Topologie** : Alpha attendue sur infra dédiée (ADR 0002) via l'image compose **uniquement** (pas `company-os-up.sh` hôte) ; `HSM_DOCKER_BASH=1`, `HSM_DOCKER_BASH_NETWORK` = none, `HSM_CHAT_SAFETY_FAIL_CLOSED=1`, `HSM_STRICT_SECURITY_MODE=1`, `HSM_SELF_IMPROVEMENT_AUTONOMOUS_APPLY` absent, `principal_token_required` sur la company Alpha.
3. **Canary** : 1 company allowlistée, 100 % du trafic Alpha (il n'y a pas de réplicas), durée 7 jours. Métriques d'abort (à instrumenter d'abord, elles n'existent pas) : TTFT p95 > 5 s, erreurs 5xx > 0.5 % (ADR 0003), tool success < 90 %, tout `safety_decision=block` sur sortie, tout run `running` > 15 min, dépense > cap journalier, tout `governance_events` origin=system sur `self_improvement_apply`.
4. **Rollback** : redeploy du digest précédent (< 10 min, à chronométrer en drill) + PITR (RTO 60/90 min déclaré, jamais exercé) ; les migrations étant forward-only, **tout schéma nouveau doit être additif et compatible N-1** avant tag.
5. **Owners** : release/on-call/DB/sécurité = Arnaud Bellemare (seul nommé) ; backup et vérificateur indépendant absents = bloquant Beta, à accepter explicitement pour l'Alpha.

## 10. Questions bloquantes

1. Quelle topologie est le sujet de release : image compose ou stack `company-os-up.sh` sur hôte ? (change la sévérité de S0-1)
2. `HSM_SELF_IMPROVEMENT_AUTONOMOUS_APPLY` a-t-il été posé sur un environnement ? Le ledger dit oui (6 applies daemon), aucune config trackée ne le montre.
3. Quand la facturation GitHub Actions sera-t-elle rétablie ? Sans CI, aucun required check n'existe.
4. Quel est le SHA du candidat ? Le fix gateway est sur une autre branche avec test non exécuté.
5. Existe-t-il un drill PITR/rollback daté ? (NON-BLOQUANT pour Alpha si accepté par écrit, BLOQUANT pour Beta)
6. La company Alpha a-t-elle `principal_token_required` ? (sinon S1-5 s'applique directement)
7. Y a-t-il un juge d'eval distinct du modèle de production et des identifiants pour la lane d'eval ? (NON-BLOQUANT Alpha, BLOQUANT Beta)

## 11. Patch list priorisée

**Aujourd'hui**
- `company-os-up.sh` : `HSM_DOCKER_BASH` défaut `1`, réseau `none` ; ou retirer `bash` du registre worker par défaut.
- Merger le fix gateway et exécuter `cargo-reliable.sh test --test runtime_chat_gateway` rouge/vert (nécessite ≥24 GiB).
- Commit + push de l'arbre (ADR, SLO, owners, evidence, fixes B-02..B-09) ; taguer le candidat.
- Sweeper des runs `running` à lease NULL + receipt ; alerte fraîcheur.
- Retirer/verrouiller le chemin d'apply daemon sans principal ; ajouter `approved_by`.

**Cette semaine**
- Fence des résultats d'outils sur le chemin worker ; `HSM_CHAT_SAFETY_FAIL_CLOSED=1` ; screening des sorties worker/skill.
- `principal_token_required` forcé ; plan RLS/GUC ; test cross-tenant A→B.
- Health → 503 quand `postgres_ok:false` ; `LlmHealthCheck` enregistré.
- `LlmClient` partagé (breaker/sémaphore persistants) ; jitter ; 429/503 sur épuisement de lease.
- Fixtures `.ci/eval-cache` committées ; CI rétablie ; artefact `eval_release_matrix` obligatoire dans le gate.
- Réactiver la validation `inputSchema` MCP avant dispatch ; rôle owner/admin sur `adopt force`.

**Plus tard**
- Exposer `services/executor` comme backend de `bash` ; limites CPU/RAM (cgroup/rlimit) ; durcissement compose (`read_only`, `cap_drop`, limites).
- Instrumenter TTFT/p95/erreurs/tool-success ; dashboards et règles d'alerte versionnés ; pager.
- Ratchet pré-apply + fenêtre historique ; juge distinct ; synthèse/arbitrage multi-agent si la capacité est réclamée ; tool calling parallèle ou retirer le claim.
- Remédier ou re-justifier les 29 exceptions cargo avant le 2026-10-15 ; cosign des images ; SAST + secret scan en CI.

---

## 12. Journal des correctifs (session du 2026-09-16, après l'audit)

Diff complet des fichiers touchés : `claudedocs/patches/2026-09-16-release-fixes.patch` (26 fichiers + `tests/runtime_chat_gateway.rs`, liste dans `…-release-fixes.files`). Rien n'est committé : l'arbre est partagé et plusieurs de ces fichiers portent aussi des hunks non committés d'autres sessions.

| Finding | Correctif | Preuve |
|---|---|---|
| **S0-1** bash hôte | `src/harness/posix_sandbox.rs` réécrit en résolveur fail-closed : macOS → `sandbox-exec` deny-default (lecture système, écriture cwd+tmp, pas de réseau ; `HSM_BASH_ISOLATE_NETWORK=1` pour rouvrir) ; Linux en conteneur (`/.dockerenv`, `/run/.containerenv`, `HSM_CONTAINER_BOUNDARY=1`) → le conteneur est la frontière ; hôte Linux nu → refus sauf `firejail`/`unshare` ou `HSM_UNSAFE_HOST_BASH=1`. Les deux chemins `bash -c` et `argv` de `shell_tools.rs` passent par `host_bash_command`/`host_argv_command` (fallibles). Résultats d'outils fencés `<<<retrieved:tool_result>>>` (`agent_transport_adapter.rs`) + politique « retrieved content » injectée dans les prompts worker et agent-chat (`http_worker.rs`, `http_companies.rs`). Docs `.env.example`, `company-os-up.sh`. | Profil seatbelt calibré à la main sur cet hôte (home lecture/écriture bloqués, réseau bloqué, cwd écrit, python/git fonctionnent) ; 7 tests unitaires du résolveur + 1 test de fence écrits ; `cargo check --lib` vert |
| **S1-3** chat hors gateway | Commit `0b3f779c` (branche `claude/hopeful-sanderson-07d615`) appliqué à l'arbre : `post_company_runtime_chat_completion` ouvre un run gouverné, entre le scope gateway, passe `CompanyRuntimeChatScope` à l'executor, règle le run en erreur sur refus. | `git apply` propre ; `cargo check --lib` vert ; `tests/runtime_chat_gateway.rs` **non exécuté** (plancher 24 GiB, disque 2 GiB) |
| **S1-4** apply daemon | Le cycle n'applique plus jamais : il lève une sonnette `company_approval_requests` (`action_type='self_improvement_apply'`, 7 j, idempotente) par proposition `replay_passed` ; l'application reste sur `POST …/apply` authentifié. `HSM_SELF_IMPROVEMENT_AUTONOMOUS_APPLY` retiré (warning une fois) ; `HSM_SELF_IMPROVEMENT_RAISE_APPROVALS` (défaut on) ; `CycleStats.approvals_raised`. Doc `SELF_IMPROVEMENT_CLOSED_LOOP.md`. | test sqlx `default_cycle_keeps_replay_passed_proposals_in_shadow` étendu (sonnette 1 puis 0, `requested_by` = daemon) — **non exécuté** ; `cargo check --lib` vert |
| **S1-6** zombies | `agent_runs::reconcile_leaseless_running_runs` (lease NULL + heartbeat NULL + âge > `HSM_LEASELESS_RUN_STALE_HOURS`, défaut 24 h) : run event `leaseless_run_reconciled` → `cancelled` avec `reason` → receipt `governance_events`, sous transaction tenant et re-vérification sous verrou ; appelé à chaque `automation_tick`. | Prédicat sélectionne exactement les 57 lignes ; UPDATE + insert receipt exécutés puis **ROLLBACK** (57 toujours `running`) ; `cargo check --lib` vert |
| **S1-7** safety fail-open | `chatSafetyFailsClosed` : ferme sous `NODE_ENV=production` (l'image compose le pose) ou strict mode ; seul `HSM_CHAT_SAFETY_FAIL_CLOSED=0` rouvre. | `chat-safety-policy.test.mjs` 8/8 (2 assertions ajoutées) ; tsc 0 erreur ; oxlint 0 |
| **S2-9** breaker/sémaphore | `shared_llm_client()` (`OnceLock`) sur `/v1/chat/completions` et `/v1/models` ; jitter 0.5–1.5× sur les délais de retry (`jittered_retry_delay`, plancher Retry-After conservé). | test unitaire écrit (non exécuté) ; `cargo check --lib` vert |
| **S2-10** health 200 | `/api/company/health` → 503 (`probe_ok:false`) si Postgres injoignable ou worker enregistré stale/stopped ; `degraded` et 0 worker restent 200. Doc `COMPANY_OS_AGENT_CHAT_LAUNCH.md`. | test `company_health_exposes_worker_supervision_without_postgres` mis à jour (503) — non exécuté ; `cargo check --lib` vert |
| **S2-12** métriques mortes / corrélation | `hsm_llm_requests_total{outcome}`, `hsm_llm_tokens_total{direction}`, `hsm_llm_request_seconds` dans le registre réellement servi (`control_loop_metrics`), alimentés par `LlmClient` et par le chemin worker (`HttpChatService::call`). Console : `X-Correlation-Id` (UUID) par requête, propagé à chaque appel Rust via `companyOsServerFetch`, renvoyé au client et dans `stream_open`. | `cargo check --lib` vert ; tsc 0 ; oxlint 0 ; suites transport/fence/idempotency 19/19 |
| **S2-13** inputSchema MCP | `execute_prepared_registry_tool` valide les arguments contre l'`inputSchema` découvert (type/enum/required/properties/items) avant l'appel externe ; refus `mcp_tool_arguments_schema_mismatch`. | `cargo check --lib` vert |
| **S2-14** adopt force | `adopted_by` = principal admis (claim divergent → 403) ; `force` exige owner/admin actif. | `cargo check --lib` vert |
| S1-5 | Ré-évalué : `require_principal_token` est déjà **true par défaut** (`work_package_governance.rs:1172`), 0 company sur 139 ne l'assouplit ; reste ouvert : RLS désactivé sur 15 tables (projet GUC), bearer transport global. | sonde DB |

**Non fait dans cette session (et pourquoi)** : S0-2 commit/push/tag (arbre partagé, décision opérateur ; script fourni) ; S1-8 CI/evals (facturation GitHub ; fixtures `.ci/eval-cache` à produire avec un provider) ; S2-11 limites CPU/RAM du sandbox Linux (binaire Linux-only, non compilable ici) ; `LlmHealthCheck` sur `/ready` (sonderait le provider toutes les 5 s) ; drill PITR ; owners/backup ; 29 exceptions cargo.

**Vérification honnête** : `cargo check --lib` PASS (1 m 27 s) sur tout le Rust modifié ; `cargo check --lib --tests` **interrompu** à 2.0 GiB de disque libre (modules de test non type-checkés) ; aucun test Rust exécuté ; Console : tsc PASS, oxlint PASS sur les fichiers touchés, `chat-safety-policy` 8/8, `agent-chat-transport-hardening`+`prompt-data-fence`+`agent-chat-turn-idempotency` 19/19 ; `agent-red-squigglies` PASS.

---

## Clôture des bloqueurs « impossibles à fermer par du code » — 2026-09-16/17

Décisions de l'opérateur prises dans la session (nettoyage disque, repo GitHub, redémarrage Postgres, owners) ; chaque ligne cite la preuve.

| Bloqueur | État | Preuve |
|---|---|---|
| HEAD 90 commits devant `origin/main`, 41 entrées sales | **fermé.** Correctifs d'audit committés `a9adf7f8` (28 fichiers, hunks de cette session seulement : `registry.rs` avait 78 lignes étrangères laissées dans l'arbre) ; outillage PITR `83c82d32`. `origin` pointait vers `PermutationResearch/HSM-II`, dépôt **privé existant** visible uniquement par le compte `PermutationResearch` (le « Repository not found » venait du compte `arnaudbellemare` actif dans `gh`). Poussé : branche `fix/company-os-fixture-isolation` (nouvelle) et `main` 310adb16→83c82d32 (fast-forward, 92 commits) ; sous-module SDK `fix/client-defaults` e0341d2 poussé sur `HSM-II/Company-OS` (public) pour que le gitlink résolve. Restent 13 fichiers sales appartenant à une session parallèle active (guardrails/memory-admission, édités jusqu'à 20:04). | `git rev-list --left-right --count origin/main...HEAD` = 0/0 ; `gh api repos/PermutationResearch/HSM-II/branches/main` = 83c82d32 |
| `hsm_console` refuse de démarrer : 48 migrations non publiées | **fermé.** Reproduction exacte de `migration_provenance` : 429 appliquées, 429 publiées sur `origin/main`, 0 non committées, 0 modifiées localement. | commande rejouée en session (blob sha `git hash-object` vs `git ls-tree origin/main -- migrations/`) |
| 8,8 GiB libres ; tests Rust ≥ 24 GiB | **partiel : 21,3 GiB.** Supprimés (caches reconstructibles, approuvés) : `external/company-os-desktop/target` 5,1 G, deux `target/` de worktrees 3,4 G, `web/company-console/.next` 1,4 G, `node_modules` d'un worktree 0,7 G, sccache 0,3 G, log beads tronqué 0,5 G. L'opérateur a refusé `cargo clean` du `target/` principal (+7 G) et `website-clones` (session Codex parallèle). Les tests Rust restent **non exécutés**. | `df` avant 8,8 → après 21,6 GiB (21,3 après la drill) |
| Artefacts `hsm.eval_release_matrix.v1` candidate/baseline absents | **ouvert (build).** Seul le validateur existe (`eval_release_gate.py`) ; aucun émetteur de `hsm.eval_sample_result.v1` / `hsm.eval_cost_evidence.v1` dans le dépôt. Il faut : 18 cellules (3 surfaces × 3 paliers hosted/local/mid_tier × compaction 1/5) × ≥ 5 échantillons × 2 artefacts = 180 exécutions réelles avec preuve de facturation (OpenRouter `generation` pour `provider_billed`, Ollama pour `local_metered`), digests scellés, sous budget fixe. Clé OpenRouter présente, `ollama` installé mais aucun modèle listé. Estimation honnête : plusieurs heures de développement couplé au runtime (contrôle des rounds de compaction, sélection de surface d'outils) + dépense modèle à autoriser. | `grep -rl eval_sample_result scripts src crates` → validateur et son test uniquement |
| Dix cas Velora × trois bras avec revue humaine indépendante | **ouvert (humain).** Le scorer refuse d'inférer ; il faut 30 enregistrements conformes à `schemas/gestion_velora_lighthouse.v1.json` (10 cas × manual / model_only / company_os) produits par les opérateurs de chaque bras, avec `evidence`, `measurements.*.evidence_ref`, `operator_effort` et `independent_review` remplis, puis `node scripts/gestion-velora-lighthouse.mjs --require-ready --results <dir>`. Rien à fabriquer côté code. | `docs/company-os/GESTION_VELORA_LIGHTHOUSE.md` |
| Drill PITR impossible (WAL archiving off, disque) | **fermé sur ce poste.** `archive_mode=on` + `archive_command` idempotent/vérifié/atomique + `archive_timeout=300` via `scripts/company-os-postgres-wal-archiving.sh enable`, redémarrage `brew services restart postgresql@16` (8 s, 2 connexions — les miennes). Drill `scripts/company-os-postgres-pitr-drill.sh` sur le cluster d'exploitation : base backup 7331 MiB vérifié en 53 s, sentinelle insérée puis supprimée, `recovery stopping before commit of transaction 70645602`, promotion sur le port 5499 en 7 s, lecture vérifiée en 9 s (objectif 3600 s), lag d'archive 1 s (objectif 300 s), 429 migrations / 139 companies / 420 017 governance_events bornés exactement, 48 rôles identiques, smoke de lecture en rôle `hsm` : **14/14**. Non prouvé : durabilité hors-hôte (archive = répertoire local), bascule en écriture, second hôte. L'archive croît jusqu'à 16 MiB / 5 min d'activité : `prune --base` sur le dernier base backup vérifié. | `docs/company-os/evidence/pitr-drill-2026-09-17/drill.json`, `POSTGRES_PITR_PLAN.md` (ligne 2026-09-17), `REVIEW_CLOSURE_LEDGER` F-003 |
| Backups opérationnels et vérificateur indépendant non assignés | **ouvert par décision.** Le fondateur confirme qu'aucune seconde personne n'existe ; `OPERATIONAL_OWNERS.md` le consigne explicitement (les neuf gates de maturité restent rouges : le vérificateur doit être un principal distinct avec sa propre clé). | `docs/company-os/OPERATIONAL_OWNERS.md` § « Backups and the independent verifier » |
