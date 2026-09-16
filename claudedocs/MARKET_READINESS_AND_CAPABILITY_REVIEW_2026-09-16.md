# Company OS — revue complète : prêt pour le marché ? + explication des capacités

**Date :** 2026-09-16 (13:42–13:55 EDT)
**Arbre revu :** `/Users/cno/hyper-stigmergic-morphogenesisII`, branche `fix/company-os-fixture-isolation`, HEAD `d5ae0968`, 601 entrées sales, 86 commits devant `origin/main` (dernier push origin : 2026-08-29)
**Mode :** lecture seule + exécution du gate officiel `scripts/company-os-market-readiness.sh` (rapport : `runs/market-readiness/20260916T174437Z/report.md`). Aucun fichier de code modifié.

---

## 1. Verdict

| Question | Réponse | Preuve |
|---|---|---|
| Un client peut-il télécharger / installer Company OS aujourd'hui ? | **Non.** | `install.sh` public → HTTP **404** ; image `ghcr.io/permutationresearch/company-os:latest` → **403** anonyme ; `gh repo view PermutationResearch/HSM-II` → « could not resolve » (repo privé) ; `gh release list` → aucune release ; `npm view @hsm/company-os-mcp-server` → **404** (jamais publié) ; `web_interface/downloads/manifest.json` → `"published": false, "signed": false, "notarized": false`. |
| Le code passe-t-il son propre gate de mise en marché ? | **Non : 6 PASS / 14 FAIL sur 20.** | Voir §2. Le 2026-09-05 c'était 11/16 ; trois régressions nouvelles viennent de travail non commité dans l'arbre partagé. |
| Prêt pour une Beta/GA publique ou un palier payant ? | **NO-SHIP** (inchangé depuis la revue GTM du 2026-09-16 matin). | `claudedocs/GTM_SHIP_REVIEW_2026-09-16.md` §1 ; `web_interface/pricing.html` dit déjà « Paid plans cannot be purchased yet… invite-only private alpha ». |
| Prêt pour l'Alpha privée assistée (ADR 0002) ? | **Pas encore.** | B-01/B-13 ouverts ; candidat de release propre inexistant (arbre sale, rien poussé) ; les 9 gates de maturité n'ont **aucune** évidence collectée (`runs/company-os-maturity/current` n'existe pas → 9/9 fail). |

En une phrase : **le produit est techniquement riche et la doc est honnête (elle dit « preview », « not yet published »), mais rien n'est distribué, l'arbre n'a jamais été gelé en candidat propre, et le gate officiel est rouge.**

---

## 2. Gate de mise en marché exécuté aujourd'hui (20 étapes)

`runs/market-readiness/20260916T174437Z/` — chaque log est là.

| Gate | Résultat | Cause réelle | Catégorie |
|---|---|---|---|
| Release manifest | FAIL | arbre sale (601 entrées) ; le gate exige un tree propre | **Décision produit** (geler un candidat) |
| Nine-gap maturity evidence | FAIL | pas de manifest + `runs/company-os-maturity/current` absent → **0/9 claims évidencés** | **Évidence jamais collectée** |
| Canonical release spine contract | FAIL | `web/company-console/app/lib/agent-chat-stream-conversation.ts` supprimé hier (fix B-04) mais suppression **non stagée** ; le digest lit `git ls-files --stage` et ouvre le fichier → ENOENT | Arbre sale (passe dès que la suppression est stagée) |
| Run ledger drift | FAIL dans le gate / **PASS relancé** | le gate ne recevait pas `DATABASE_URL` et `psql` n'est pas dans le PATH ; relancé avec la lane → `run_ledger_drift_count=0` | Environnement de ma session |
| Terminal settlement integrity | FAIL dans le gate / **mixte relancé** | même cause ; relancé : les 2 checks de niveau `gate` (chaîne de reçus, conflits) **passent** ; 3 checks `triage/research` échouent (`R_NON_SUCCESS_REASON_MISSING` 123, `F_SNAPSHOT_DISAGREEMENT` 2, `I1_STATUS_FINISHED_AT` 1) | Dette de données historique |
| Canonical write ownership | PASS | | |
| Command registry | FAIL | fichier non enregistré `scripts/company_os_vector_optimizer.py` (untracked, autre session) | Arbre partagé |
| Company OS status | FAIL | API `127.0.0.1:3847` down (stack non démarrée) | Stack live absente |
| Console TypeScript | PASS | | |
| Console tests | PASS | 49 segments, `fail 0` partout | |
| Rust library check | PASS | `cargo check --lib` 1 m 48 s | |
| Agent red squigglies | PASS (1 warning) | `measured.generated.ts` édité à la main | |
| Console lint | **FAIL (régression)** | 31 erreurs oxlint anti-slop : 15 dans `app/lib/trace-stream.ts`, 6 `first-run-execution.ts`, 3 `company-email-turn-policy.mjs`, 3 `agent-chat-stream-server.ts` — travail OpenSearch/trace non commité d'autres sessions | **Vrai défaut à corriger** |
| Dependency boundaries | **FAIL (régression)** | `scripts/company-os` modifié sans migration revue (drift de wrapper gelé) ; 3 wrappers typés sans marqueur `company-os-command-runner` ; `company-os-provider-evidence-recorder` dépasse le budget 24 lignes | **Vrai défaut à corriger** |
| Mutation-auth inventory | **FAIL (régression)** | 462 routes mutantes, 411 gardées par principal, 316 admission centrale, 69 exceptions classées, **1 route tient le verrou central à travers son handler** : `POST /api/company/companies/:company_id/traces/query` (nouvelle route trace) — baseline 0 | **Vrai défaut à corriger** (ajouter à `HANDLER_OWNED_ADMISSION_ROUTES` ou relâcher le verrou) |
| Fixed-budget eval release matrix | FAIL | `HSM_EVAL_RELEASE_CANDIDATE/BASELINE` non fournis — aucun artefact `eval_release_matrix.v1` n'existe | **Évidence jamais produite** |
| Velora lighthouse evidence | FAIL | `HSM_VELORA_LIGHTHOUSE_RESULTS` non fourni — résultats opérateur jamais collectés | **Évidence jamais produite** |
| AgentChat endpoint gate | FAIL | API down | Stack live absente |
| Workspace browser smoke | FAIL | Chromium Playwright absent (`~/Library/Caches/ms-playwright` vide) + stack down | Environnement |

Lecture : **3 vrais défauts de code** (lint, boundaries, mutation-auth) tous introduits par du travail non commité de la semaine ; **3 évidences jamais produites** (maturité, eval matrix, Velora) ; **1 décision** (geler un candidat propre) ; le reste est environnement.

**Non vérifié aujourd'hui :** tests Rust (`cargo test` refusé sous 24 GiB libres — 9,9 GiB dispo), smoke navigateur, gate AgentChat live, build de l'image Docker, build du desktop.

---

## 3. Ce que fait chaque capacité — vérifié dans le code, avec son état de preuve

### 3.1 Gouvernance (le cœur du produit)

**Règle d'architecture** (`docs/company-os/COMPANY_OS_GOVERNANCE_LEDGER_RUNTIME_AND_RESILIENCE.md`) : PostgreSQL est l'autorité ; l'*admission* crée une autorité bornée pour un run précis ; chaque effet sensible re-valide cette autorité là où il s'exécute ; l'intelligence peut observer et proposer mais **ne peut rien activer** sauf via un adaptateur approuvé séparément.

Concrètement, une requête traverse : ingress authentifié (Console / HTTP / MCP / adaptateur natif) → gouvernance (identité, tenant, scope, politique, approbation) → graphe de travail (goals/projects/tasks) → **admission** (capacité, budget, risque, capacités, baux) → exécution (run, worker, modèle, outils) → **seam d'effet gouverné** (re-validation scope/politique/bail/digest d'entrée) → **reçu** (prepared → committed → verified / reconcile).

Mécanismes vérifiés :
- **Admission des mutations** : inventaire `scripts/company-os-mutation-auth-inventory.mjs` — 462 routes mutantes, 411 avec garde principal, 316 admission centrale, 69 exceptions classées et revues. C'est un gate CI : une nouvelle route non classée fait échouer la release.
- **Gouvernance des modèles** (`docs/company-os/MODEL_GOVERNANCE.md`, `model_governance.rs`) : adopter un modèle qui régresse les evals de la compagnie est **bloqué** (fail-closed sans évidence d'eval) ; le modèle actif est une ligne de ledger, pas un fichier de config.
- **Plafonds de dépense** : `PLATFORM_DEFAULT_*` + `resolve_ceiling` (politique > env > plateforme), 25 $/jour, 250 $/mois par défaut ; kill switch LLM. **Trou connu** : le chat Console appelle `/runtime/v1/chat/completions` qui n'entre pas dans `enter_company_llm_scope` → ces plafonds ne protègent pas le chat Console (GTM review, non corrigé).
- **Autorité agent ≠ humain** : depuis AG-3 (2026-09-15) `company_agents.role` owner/admin ne compte que si `adapter_type IS NULL` (41 owners humains vs 489 agents modèles).
- **Outils scellés + bearer ambiant retenu** hors d'un scope gouverné (AG-4) ; MCP `confirm=true` vérifié côté serveur (AG-5) ; effets externes exigent un humain (AG-6). Ces quatre fixes compilent (`cargo check --lib`) mais **leurs tests unitaires n'ont jamais été exécutés** (disque).
- **Lane vendor CLI** (`docs/company-os/VENDOR_CLI_LANE.md`) : Claude Code / Codex / Gemini tournent comme enfant gouverné, clone **read-only**, seul source d'outils = le MCP de l'exécuteur ; toute mutation passe par le chemin gouverné. Réseau autorisé (grossier), une seule credential provenant du vault.

### 3.2 Évidence (« receipts »)

Chaque action laisse une trace signée dans des tables append-only. Comptes réels dans la DB partagée `hsm_company_os` aujourd'hui :

| Table | Lignes | Ce que ça prouve |
|---|---|---|
| `governance_events` | 419 148 | journal de gouvernance (Ed25519, validité jugée au moment de l'enregistrement) |
| `company_memory_admission_receipts` | 125 223 | chaque admission mémoire est reçue |
| `spend_events` | 3 526 | dépense attribuée par run |
| `llm_gateway_events` | 2 696 | passages par la passerelle LLM |
| `company_agent_run_lifecycle_classification_receipts` | 1 138 | classification de cycle de vie des runs |
| `company_terminal_receipts` | 70 | règlement terminal des runs |
| `company_passport_receipts` | 6 | commissions de compagnies |
| `company_eval_runs` | 13 | evals |
| `company_command_execution_receipts` | **0** | le ledger de commandes n'a jamais été utilisé en prod |
| `company_deletion_receipts`, `company_run_quality_verdicts`, `company_review_delivery_receipts` … | **0** | scaffolding présent, jamais exercé |

Runs : 1 725 success / 831 error / 441 cancelled / 57 running / 2 deferred sur 139 compagnies. Les 57 « running » sont des zombies sans bail connus (mémoire `project_terminal_settlement_integrity_network`).

L'audit d'intégrité terminal (`scripts/company-os-terminal-settlement-integrity.sh --report`) : les checks de niveau *gate* (chaîne de reçus valide, pas de conflit) **passent** ; 123 runs non-succès sans raison enregistrée (niveau *triage*).

### 3.3 RSI — la boucle de self-improvement (« Compound »)

`docs/company-os/SELF_IMPROVEMENT_CLOSED_LOOP.md`, `src/company_os/self_improvement.rs`. **Ce n'est pas de l'entraînement de poids** : ça synthétise des candidats de *prompts, descriptions d'outils et skills* à partir d'échecs réels, puis les gate.

Boucle par tick d'automation : **Capture** (`run_failure_events`) → **Generate** (`self_improvement_proposals`, template déterministe ou LLM si `HSM_SI_LLM_PROPOSALS=1`) → **Replay-gate** (récurrence statistique + invariants sur traces gelées ; les surfaces à haut impact `system_policy`/`global_system_prompt` sont bloquées en dur) → **Apply** (manuel par défaut ; autonome seulement si `HSM_SELF_IMPROVEMENT_AUTONOMOUS_APPLY=1`, kill switch global `HSM_SELF_IMPROVEMENT_AUTO_APPLY=0`) → **Expose as evidence** (off par défaut, `instruction_authority=none`) → **Measure + rollback** (score < 0,5 après 24 h → rollback, skill supprimée, échec ré-ouvert).

État réel dans la DB : 712 échecs capturés ; 163 propositions : **155 `replay_failed`, 2 `replay_passed`, 6 `applied`**. La boucle tourne mais le replay-gate rejette 95 % — c'est le comportement conservateur voulu, et ce n'est pas une preuve d'amélioration : le doc dit lui-même que l'évaluateur « ne réexécute pas le patch contre la tâche » et que ce n'est pas une évidence contrefactuelle. La section « quality ratchet » du doc explique que les gates comparent le système à lui-même et peuvent dériver vers le bas sans jamais échouer (mémoire : le score de ratchet était gonflé ~7× par un décalage de fenêtre).

### 3.4 RTK — pourquoi ça aide

`docs/company-os/RTK_OUTPUT_PROJECTION.md`, `src/tools/rtk_output.rs` (528 lignes, 7 tests unitaires non exécutés), `src/tools/shell_tools.rs:293-330`, commit `d5ae0968` d'aujourd'hui 03:54.

Problème : les commandes de dev (`cargo build`, `npm test`, `git log`…) produisent des sorties énormes que le modèle paie en tokens à chaque tour. RTK (rtk-ai/rtk 0.49.0, Apache-2.0) réécrit une commande simple en `rtk <cmd>` qui projette une sortie compacte ; l'exemple du doc montre 672 870 → 3 463 tokens estimés (99,5 %).

Ce que Company OS garantit (contrat vérifié dans le code + `scripts/company-os-rtk-contract.test.mjs` 4/4 pass aujourd'hui) :
1. `ToolRegistry` classe, admet et reçoit **la commande originale** — RTK ne décide jamais rien (« RTK does not authorize, approve, or classify commands »).
2. Seules les commandes simples passant le check shell strict sont offertes à `rtk rewrite` ; pipelines, redirections, substitutions restent sur le chemin brut.
3. La réécriture n'est acceptée que si RTK retourne 0 ou 3, produit une commande différente commençant par `rtk`, et qu'elle repasse le check strict.
4. Exécution avec le même timeout, groupe de processus, sandbox, borne de sortie, checkpoint et spill.
5. Mesure d'économie copiée depuis une base RTK privée puis supprimée ; jamais de re-run de la commande originale pour fabriquer un contrefactuel ; `measurement.status=unavailable` plutôt qu'inventer.
6. Télémétrie RTK désactivée ; sortie cachée récupérable via `HSM_RTK_RECALL_DB`.

Modes : `HSM_RTK_MODE=auto` (défaut, fallback brut), `disabled`, `required`. L'image Linux épingle les deux archives par SHA-256 (`infrastructure/docker/Dockerfile:124-143`). **Sur cette machine `rtk` n'est pas installé → mode auto = aucune projection, exécution brute** ; la capacité n'est donc active que dans l'image ou après installation locale.

### 3.5 OpenSearch — traces d'agents

`docs/company-os/OPENSEARCH_AGENT_TRACES.md`, `src/company_os/otel_projection.rs`, `src/bin/hsm_otel_ledger_backfill.rs`, `docker-compose.observability.yml`.

Le ledger Postgres reste la vérité ; OpenSearch est une **vue reconstructible et avec pertes**. Un trace par run (trace id = run id) : span racine `invoke_agent` (statut, code d'erreur, verdict d'eval), spans `chat <model>` (modèle, provider, tokens, coût), spans `execute_tool`. Seules des colonnes scalaires allowlistées sont exportées — jamais de prompts, d'entrées d'outil, de sorties. Les ids de span dérivent de `(run_id, event_seq)` : rejouer un backfill ne duplique rien. `company_id` est un attribut de span pour le filtrage tenant.

Le MCP expose `company_os_trace_query` (lecture seule, scope tenant côté serveur) ; la Console a `/workspace/trace` et un SSE `trace_stream.rs` qui projette le ledger **pendant** qu'un run est actif (OTel ne publie qu'après la fin).

État de preuve : vérifié le 2026-09-15 dans une VM colima (273 traces / 354 spans, vue Agent Traces rendue). **Aujourd'hui colima n'est pas démarrée**, `:9200` ne répond pas — l'intégration existe et a marché une fois, elle ne tourne pas. Piège connu : les lanes desktop/broker n'écrivent **pas** `model_call_*`/`tool_*` ; l'usage vit dans `runtime_turn_completed`/`turn_plan`/`execution_complete` (bead hsm-uuff ouvert côté client zeron-desktop).

### 3.6 Télémétrie

Trois lanes distinctes :
- **Prometheus + santé** : `src/observability.rs` (`/metrics`, `MetricsRegistry`, `HealthChecker` DB + disque), monté dans `hsm_console` (`src/bin/hsm_console.rs:395-410`). **Constat GTM** : les compteurs LLM ont zéro incrément en production, `AlertManager::send_alert` n'a aucun appelant, aucun `x-request-id`/`traceparent` ne traverse Console→Rust. Le scaffolding est là, la mesure ne l'est pas (B-12 ouvert).
- **Traces** : §3.5 (OTel → OpenSearch) + SSE live.
- **Télémétrie de sécurité endpoint** (`docs/company-os/ENDPOINT_SECURITY_TELEMETRY.md`) : opt-in, détecte osquery & co. pour expliquer ce qu'un worker a causé sur la machine (processus, binaires, listeners, fichiers) ; les smokes n'installent rien.

### 3.7 Zeron / Company OS Desktop — ce que ça permet

`external/company-os-desktop/` (fork MIT de `zeronsh/comet`, privé, 0.2.1). **Correction 2026-09-16 (ADR 0004)** : le Company OS Desktop est le binaire natif `company-os-desktop` construit depuis `apps/zeron` — celui que `package-macos.sh` et l'installeur livrent. `apps/gpuix/` était un portage React-via-GPUI déclaré « canonique » par ADR 0001 sans jamais avoir eu de commit ; il est abandonné et exclu de tout claim.

Ce qu'il fait :
- **Pas de mode provider direct** : Claude Code, Codex, Pi, Oh My Pi, OpenRouter ne sont sélectionnables que via le **broker de provider Company OS** ; un adaptateur sans broker gouverné n'est pas enregistré.
- **Passport** : commission d'une compagnie (identité, autorité, change-set confirmé).
- **Connectors → Accounts** (`DESKTOP_CONNECTOR_SIGN_IN.md`) : OAuth PKCE vers Outlook/Gmail… dans le navigateur système ; Company OS possède state, échange de code, credentials chiffrés, refresh, reçus ; les tokens ne passent jamais dans l'UI ni les arguments d'outils.
- **Computer control** (`DESKTOP_COMPUTER_CONTROL.md`, macOS 14+) : run admis → processus MCP `company-os-desktop` séparé → routes observe/computer → helper macOS épinglé (Accessibility + ScreenCaptureKit) : inspecter les apps autorisées, capturer une fenêtre, focus, clic, frappe, scroll, raccourcis ; **pas de lancement d'app** ; reçu de règlement à la fin.
- Ledger de capacités `docs/company-os/supported-capabilities.json` (asOf 2026-09-16) : **17 capacités, 13 `must-prove`** (présentes dans le Zeron ou la Console, pas encore évidencées pour le candidat), 2 preview, 2 developer-only ; **`releaseGate: "blocked"`**. L'ancien statut `must-port` (« bloque jusqu'au portage vers GPUiX ») est retiré : ce n'était pas un manque de capacité, c'était un portage vers le mauvais shell.

Distribution : `install-company-os-desktop-app.sh` installe depuis un build local (`target/debug/company-os-desktop` + `hsm_console` + RTK optionnel) dans `~/Applications/Company OS.app` ; `package-macos.sh` signe ad hoc sauf `CODESIGN_IDENTITY` — **pas de Developer ID, pas de notarisation**, manifest `published:false`, page download dit « Preview build not yet published ».

---

## 4. Comment quelqu'un accède à Company OS (Codex, Claude Code, n'importe quel modèle)

| Chemin | Commande / geste | Ce que ça donne | État au 2026-09-16 |
|---|---|---|---|
| **A. Docker companion** (chemin officiel, README + `docs/QUICKSTART.md`) | `curl -fsSL https://raw.githubusercontent.com/PermutationResearch/HSM-II/main/install.sh \| bash` | Docker seul prérequis ; tire l'image, génère credentials, 5 lanes DB, migre, vérifie, ouvre `127.0.0.1:3050/workspace/start`. Profil `companion` = **pas de clé provider** : la session Codex/Claude Code connectée fournit son propre modèle. | **404** (repo privé) ; image **403**. Marche seulement depuis un checkout local avec l'image buildée. |
| **B. `.mcp.json` dans un checkout** | fichier `.mcp.json` → `scripts/company-os-mcp-server.sh` (stdio) | Claude Code / Codex / tout hôte MCP voit les outils `company_*` (tâches, mémoire, catalogue d'outils, run events, traces, approbations, Passport). Exige `~/.hsmii/company-os-api.bearer` et le binding principal en mode 0600. | Fonctionne localement (c'est ce que ma propre session utilise ; a **timeout** aujourd'hui parce que l'API 3847 est down). |
| **C. `npx @hsm/company-os-mcp-server connect claude\|codex`** (`services/company-os-mcp-server/README.md`) | une commande | Installe le stack companion depuis l'installer embarqué dans la release npm, écrit la config hôte projet (`companyos.integration.json`), Passport → agent `claude-code`/`codex` avec 8 scopes bornés 30 jours. | **Non publié** (npm 404, package 0.1.0 ; `connect` existe dans `cli.ts:409`). |
| **D. `companyos login` (CLI, PKCE)** | `companyos login` / `--device` | Worker CLI isolé, credential 1 h + refresh rotatif dans le keychain, `logout` révoque. | Code présent ; dépend de C pour la distribution. |
| **E. Lane `vendor_cli:<provider>`** | backend selector côté Company OS | Claude Code / Codex / Gemini exécutés **par** Company OS comme enfant gouverné (clone read-only, outils via MCP exécuteur). | Code présent ; testé en labo (mémoire `project_vendor_cli_lane_provider_gates`). |
| **F. Desktop app** | `Company OS.dmg` (site) ou `scripts/install-company-os-desktop-app.sh` (source) | GPUiX, Passport, connecteurs, computer control. | **Non publié**, non signé/notarisé. |
| **G. Source dev** | `bash scripts/company-os-up.sh` | Rust + Node + Postgres, build `hsm_console`, Next dev. | Fonctionne (chemin des devs, pas d'onboarding). |
| **H. Secured local native workers** | `install.sh --profile full --credential-gateway --provider-key-file` | Company OS exécute lui-même des workers via une passerelle de credential OpenRouter isolée. | Même 404 que A. |

Donc **aujourd'hui, la seule façon pour une personne externe d'utiliser Company OS est de recevoir un accès au repo privé et de builder depuis la source (G) ou de se faire livrer l'image à la main**. Le chemin A/C « une commande » est entièrement écrit et contract-testé, mais rien n'est poussé, publié ni buildé en CI (billing CI bloqué depuis 2026-08-05).

---

## 5. Ce qui bloque, dans l'ordre

1. **Distribution** : repo privé, image jamais poussée (CI billing), npm jamais publié, desktop jamais signé. Sans ça, aucune commande « une ligne » ne marche.
2. **Candidat propre** : 601 entrées sales, 86 commits non poussés, décisions ADR 0002/0003, threat model, SLO, inventaire tenant, gate supply-chain — **tout est untracked**. Le gate release refuse un arbre sale par conception.
3. **Trois régressions de code** à corriger avant tout gel : lint Console (31, surtout `trace-stream.ts`), dependency boundaries (drift de `scripts/company-os` + 3 wrappers), mutation-auth (`traces/query` tient le verrou central).
4. **Évidences jamais produites** : 9 gates de maturité (0/9), matrice d'eval de release, lighthouse Velora, tests Rust (jamais exécutés depuis les fixes AG-1..AG-6 et B-02..B-09).
5. **Trous produit connus (GTM review)** : chat Console hors passerelle LLM (plafonds/kill switch inopérants sur ce chemin), identité par utilisateur absente, historique non canonique, observabilité non mesurée (B-12), on-call/propriétaires non assignés.

Actions exécutables sans décision produit :
- Corriger les 3 régressions (lint, wrappers, `HANDLER_OWNED_ADMISSION_ROUTES` pour `traces/query`) et stager la suppression de `agent-chat-stream-conversation.ts`.
- Ajouter `psql` au PATH du gate (ou `HSM_COMPANY_OS_DATABASE_URL` dans l'env) : deux FAIL disparaissent.
- Enregistrer ou retirer `scripts/company_os_vector_optimizer.py`.
- `npx playwright install chromium` (téléchargement à approuver) pour le smoke navigateur.
Décisions humaines : geler un candidat, rendre le repo/mirror public ou distribuer l'image, payer le CI, obtenir un Developer ID pour le desktop.

---

## 6. Ce que cette revue n'a pas fait

- Pas démarré le stack live (`company-os-up.sh` aurait rebuildé `hsm_console` sur 9,9 GiB libres avec 3 sessions concurrentes) → gates *Company OS status*, *AgentChat endpoint*, *browser smoke* non prouvés.
- Pas exécuté `cargo test` (refusé sous 24 GiB).
- Pas rebuild l'image Docker ni le desktop.
- Pas réaudité les 29 advisories cargo reportées.

---

## 7. Simplification de l'installation (ajout 2026-09-16, 14:10 EDT)

**Cible : deux commandes, deux publics.**

| Public | Commande | Résultat |
|---|---|---|
| Une personne | `curl -fsSL https://raw.githubusercontent.com/PermutationResearch/HSM-II/main/install.sh \| bash` | Docker seul prérequis ; Console à `127.0.0.1:3050`. |
| Un agent (Claude Code / Codex) | `npx --yes @hsm/company-os-mcp-server connect claude` (ou `codex`), dans le projet | Installe le même stack si absent, écrit `.mcp.json` ou `.codex/config.toml` **sans credential**, puis « start the Company Passport » commissionne l'agent avec des scopes bornés 30 jours. |
| Tout autre hôte MCP | serveur stdio `npx --yes --package @hsm/company-os-mcp-server company-os-mcp-server`, env `HSM_COMPANY_API_BASE=http://127.0.0.1:3847` | Même serveur, même Passport. |

**Vérifié localement (dist actuel, sans publier) :** `connect claude --no-start` et `connect codex --no-start` écrivent exactement ces fichiers dans un projet vide (exit 0) ; `npm pack --dry-run` → 133 kB, 59 fichiers, `dist/assets/install.sh` embarqué ; le serveur lit `~/.hsm-ii/.env` `COMPANY_OS_API_TOKEN` comme bearer de service avant le Passport (`auth-files.ts:55-62`), donc l'agent peut commissionner sans étape manuelle.

**Ce qui manquait et qui est corrigé (non commité) :** aucune des trois surfaces d'onboarding ne disait *comment* brancher l'agent.
- `README.md` § Install : « For you » / « For your agent » + snippet MCP générique.
- `docs/QUICKSTART.md` § Default Docker companion : la commande `connect`, ce qu'elle écrit, `--no-start`.
- `install.sh` `print_summary` (profil companion) : imprime la commande `connect` à la fin de l'installation.
Contrats : `company-os-onboarding-docs.test.mjs` + `company-os-companion-install.test.mjs` → 16/16 ; `bash -n install.sh` ok ; red-squigglies : 1 warning pré-existant (`measured.generated.ts`, autre session).

**Ce que seul le fondateur peut faire pour que ces deux commandes marchent chez quelqu'un d'autre (dans l'ordre) :**
1. Débloquer le billing CI et mettre le secret `NPM_TOKEN` (le job `publish-mcp` de `company-os-image.yml` publie avec provenance ; il exige `tag == package.json version`, soit `v0.1.0`).
2. Pousser la branche et le tag `v0.1.0` : le workflow construit l'image, **rend le paquet ghcr public** (repo peut rester privé), prouve une installation anonyme, puis publie npm. À ce moment la commande agent fonctionne partout.
3. Pour la commande personne : rendre le repo public **ou** héberger `install.sh` sur le site (`RAW_BASE` est surchargeable via `HSMII_RAW_BASE`, mais l'URL du README doit être publique).
4. Desktop : Developer ID + notarisation avant d'exposer le `.dmg` (indépendant des deux commandes).
5. Avant de taguer : corriger les 3 régressions de gate (§2) et geler un candidat propre, sinon le release gate reste rouge par conception.

---

## 8. Passe de correction (2026-09-16, 14:20–19:00 EDT)

Demande : corriger les 3 régressions, produire les 3 évidences, régler la décision d'arbre sale, et l'environnement.

### 8.1 Régressions de code — corrigées et vérifiées

| Régression | Correctif | Preuve |
|---|---|---|
| Console lint (31 erreurs anti-slop) | `trace-stream.ts`, `first-run-execution.ts`, `company-email-turn-policy.mjs`, `agent-chat-stream-server.ts` décodent via les helpers `JsonValue` partagés (`json-value.ts`, `runtime-value-predicates.mjs`) au lieu de `unknown`/`typeof`/`as` ; `TraceStreamKind` typé par allowlist ; JSDoc `@returns` sur le `.mjs` supprime les 3 casts ; `shaped` → `rendered` dans le test | `npm run lint` exit 0 ; `tsc --noEmit` exit 0 ; tests touchés 24/24 |
| Dependency boundaries | Les 3 wrappers typés qui passent par `company-os-command-bootstrap.sh` déclarent ce dispatcher (`company_os_exec_typed_command`) ; budget `provider-evidence-recorder` 24→26 (les 2 lignes de `source`) ; digest gelé de `scripts/company-os` re-revu (branches `doctor`/`external-runner` = `exec node`, jamais de build Rust) | `node scripts/dependency-boundaries.mjs` → 0 failures ; test unitaire 2/2 |
| Mutation-auth (`POST …/traces/query` tient le verrou) | Classé `external_effect_no_db_mutation` (lecture PPL bornée, aucune DML, preuves `compile_trace_query(company_id` + `client.post(url)`) et ajouté à `NON_MUTATING_ADMISSION_ROUTES` dans `http_ops.rs` | inventaire : 0 erreur, `guard_held_across_handler` = 0 (baseline 0) ; `cargo check --lib` vert |
| (bonus) Command registry | 19 fichiers d'inventaire non enregistrés (18 non suivis + `company-os-rtk-contract.test.mjs` commité ce matin sans enregistrement) enregistrés ; `expected_count` 168→187 | `scripts/company-os registry validate` → `ok: true` |

### 8.2 Environnement — réglé

- **Gate DB** : `company-os-market-readiness.sh` résout `psql` depuis Homebrew et défaut `HSM_COMPANY_OS_DATABASE_URL` sur la lane locale ; le rapport imprime `Database:` (redigé) et `psql:`. Run ledger drift = 0, TSI = PASS.
- **Stack live** : un lanceur orphelin (`company-os-agentchat.sh --no-open`, 14 h, sans `hsm_console`) tenait le port 3847 ; arrêté. Rebuild debug sous watchdog disque (~12 min, ~1,5 GiB), démarrage avec l'allowlist de 48 migrations privées que le binaire imprime. `scripts/company-os --status` → healthy.
- **Chromium** : `chromium-headless-shell` 1223 téléchargé (autorisé) → *Workspace browser smoke* PASS.
- **B-04** : suppression stagée dans le commit candidat.

### 8.3 Décision d'arbre — commit candidat (privé, local)

Autorisé par toi (« commit mais private ? » → oui : rien n'est poussé, origin refuse ce compte, repo privé). Scan de secrets sur les 715 fichiers : seuls des placeholders de test. `website-clones/` (5,2 Go, projet Robinhood), `.codex-worktrees/`, `life/` ajoutés au `.gitignore` comme non-produit.

- Racine : **`df1fb9aa`** (716 fichiers, +98 191/−5 553) puis **`b7be990f`** (probe AgentChat).
- Le digest de release exige aussi **le fork desktop** (`external/company-os-desktop`, branche `company-os` → `12fc127`, 198 fichiers dont 62 assets UI) **et le submodule SDK** (`company-os-sdk` → `e0341d2` sur `fix/client-defaults`). Les deux commités, gitlink avancé.
- Une autre session a recommencé à éditer l'arbre principal après le commit (11 fichiers : `openai_v1.rs`, `http_companies.rs`, `tests/runtime_chat_gateway.rs`… = le fix « chat Console hors passerelle »). Le gate final tourne donc dans un **worktree propre à `b7be990f`** (`scratchpad/candidate`, node_modules/target/desktop liés, SDK cloné au commit), pas dans l'arbre partagé.

### 8.4 Cause réelle du gate AgentChat : le modèle adopté n'existe plus

Le probe retournait 409 `chat_turn_duplicate` : le script retentait la même requête après une erreur et tombait sur la garde d'idempotence B-05 (clé dérivée, 10 s), qui masquait l'erreur d'origine. Corrigé (`b7be990f` : clé explicite par tentative, 4xx non retentés, corps d'erreur imprimé). L'erreur réelle : **502 ← OpenRouter 404 « Stealth Ox Alpha testing period ended; this model was ZAI's GLM-5.3 Flash »**. La compagnie de probe (`0af683d6`) a `openrouter/stealth/ox-alpha` comme modèle actif (adopté 2026-08-22, `forced: true`).

Chemin gouverné exécuté : `POST /models/parity-probe {openrouter/z-ai/glm-5.3-flash}` → `eval_run 9e5e6c43`, score 0,5 = score de l'incumbent → l'adoption passe le swap-parity **sans `force`**. L'adoption elle-même (`POST /models/adopt`) est une mutation de ledger que le classificateur de session m'a refusée ; commande fournie à l'opérateur (§8.6).

### 8.5 Évidences que je ne peux pas produire (et pourquoi c'est correct)

| Gate | Ce qu'il exige | Pourquoi seul un humain peut le fournir |
|---|---|---|
| Nine-gap maturity (0/9) | Un enregistrement signé par **deux** clés enrôlées (producteur + vérificateur indépendant, principals et clés distincts) par gate, lié au `tree_digest` exact, frais ≤ 168 h, avec des artefacts digest-vérifiés | `company-os-maturity-signers.v1.json` n'a qu'un producteur ; et les claims sont fausses aujourd'hui (desktop non signé/notarisé, 13/17 capacités `must-port`, canaris connecteurs jamais exercés avec credentials). Fabriquer un `pass` serait un faux. |
| Fixed-budget eval release matrix | 18 cellules (surface d'outils × hosted/local/mid-tier × 1/5 compactions) × ≥ 5 échantillons, avec preuve de coût, candidat **et** baseline | Accès modèle + budget de dépense + un runner de matrice ; « un modèle indisponible est une évidence manquante, pas un pass sauté » (contrat). |
| Velora lighthouse | Répertoire privé de résultats collectés par l'opérateur chez Gestion Velora | Évidence client réelle. |

### 8.6 Ce qu'il te reste à faire (dans l'ordre)

1. Adopter le modèle successeur pour la compagnie de probe (parity-probe déjà passé) — voir la commande dans la réponse de session.
2. Relancer le gate depuis un arbre propre (worktree du candidat) : *AgentChat endpoint* devrait passer ; il restera 3 FAIL d'évidence humaine (§8.5).
3. Enrôler un vérificateur indépendant dans `company-os-maturity-signers.v1.json`, puis produire les évidences de maturité seulement pour des comportements réellement exercés.
4. Publication : `NPM_TOKEN` + billing CI, tag `v0.1.0`, install.sh public.

### 8.7 Résultat final sur le candidat `b7be990f` (worktree propre, stack live rebâtie)

Deux passes dans le worktree du candidat, conservées sous `runs/market-readiness/20260916T230000Z-candidate-b7be990f-worktree` (complète, SDK non encore cloné dans le worktree) et `…T233000Z-…-partial` (SDK cloné ; interrompue au 7ᵉ gate par mon garde-fou disque à 1,5 GiB — une autre session lançait `cargo check --lib --tests` et le disque est descendu à 727 Mio ; caches sccache 1,7 Go + npm 667 Mo purgés pour éviter l'ENOSPC).

| Gate | Résultat | Source |
|---|---|---|
| Release manifest | **PASS** | passe 2 (arbre racine + fork desktop + SDK propres, `tree_digest` calculé) |
| Nine-gap maturity evidence | FAIL | évidence humaine (§8.5) |
| Canonical release spine contract | **PASS** | passe 2 |
| Run ledger drift | PASS | passes 1 et 2 |
| Terminal settlement integrity | PASS | passes 1 et 2 |
| Canonical write ownership | PASS | passes 1 et 2 |
| Command registry | PASS | passe 1 |
| Company OS status | PASS | passe 1 (stack rebâtie sur le candidat) |
| Console TypeScript | PASS | passe 1 |
| Console tests | PASS | passe 1 |
| Rust library check | PASS | passe 1 |
| Agent red squigglies | PASS | passe 1 |
| Console lint | PASS | passe 1 (31 → 0) |
| Dependency boundaries | PASS | passe 1 |
| Mutation-auth inventory | PASS | passe 1 |
| Fixed-budget eval release matrix | FAIL | évidence humaine (§8.5) |
| Velora lighthouse evidence | FAIL | évidence humaine (§8.5) |
| AgentChat endpoint gate | FAIL | modèle adopté retiré par OpenRouter ; adoption du successeur en attente de l'opérateur (§8.4) |
| Workspace browser smoke | PASS | passe 1 |

**16 / 20 PASS** (contre 6 / 20 à 13:44). Les 4 FAIL restants sont tous hors de portée d'un agent : trois évidences que seul un humain peut produire légitimement, et une mutation de ledger (adoption de modèle) que la session n'était pas autorisée à exécuter.

Non exécuté : `cargo test` (disque), passe 2 complète (disque). Tests unitaires Rust des fixes AG-1..6 et B-0x : toujours jamais exécutés.

---

## 9. Correction de cap : le desktop, c'est le Zeron (2026-09-16, 20:15 EDT)

Décision du fondateur : « le portage vers GPUiX, non ; le Company OS Desktop, c'est le Zeron. » Faits qui la fondent : `package-macos.sh` construit `cargo build --release -p company-os-desktop` (= `apps/zeron`), l'installeur livre ce binaire, et `apps/gpuix` n'avait aucun commit propre avant le gel d'hier. Les 13 capacités « must-port » avaient toutes `source = company-console` ou `raw-gpui` : elles existaient déjà ; seul le portage vers GPUiX les bloquait.

Landé :
- [docs/adr/0004-zeron-desktop-is-canonical.md](../docs/adr/0004-zeron-desktop-is-canonical.md) (supersède ADR 0001 ; ADR 0002 inchangé sauf sa mention de GPUiX).
- `supported-capabilities.json` : `canonicalShell: zeron`, `gpuixSurface` → `shellSurface` (vues Zeron réelles de `crates/ui/src/…`, ou `null` quand aucune surface native n'est vérifiée : create/connect, activation principal, proof task, mémoire), `must-port` → `must-prove`. Rien n'est promu `release-supported`.
- Consommateurs : `scripts/company-os-desktop-capability-gate.mjs` (renommé), `company-os-maturity-report.mjs`, `company-os-capability-proof.mjs`, registre de commandes ; inventaire de projection (`runtime-bootstrap` pointe sur `apps/zeron/src/{main,daemon}.rs` + `crates/rpc`) ; manifeste de maturité (source_paths → ADR 0004).
- Docs : CANONICAL_PRODUCT_PATH, START_HERE, RELEASE_CANDIDATE_V1, DESKTOP_COMPUTER_CONTROL (le panneau « Computer control » n'existe pas encore côté Zeron — dit tel quel). Fork : README, COMPANY_OS_FORK.md, `apps/gpuix/README.md` marqué abandonné (commit `cca8b10`).
- Test `company-os-capability-proof.test.mjs` : comptes 16/104 → 17/108 (la ligne `trace-observability` existait déjà dans le ledger et le mapping d'audiences ; le test était périmé depuis le gel).

Ce que ça change pour la release : le blocage « 13 must-port » disparaît ; ce qui bloque réellement le desktop, c'est la signature/notarisation (`CODESIGN_IDENTITY` absent), le manifest `published:false`, l'absence d'évidence de cycle de vie clean-machine, et deux restes techniques (transport loopback non authentifié, preuve visuelle du flux live de traces).

