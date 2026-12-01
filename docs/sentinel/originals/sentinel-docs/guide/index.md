# Introduction

Sentinel is a reputation-priced AI security layer. Every request your AI product processes passes through the Sentinel Trust Layer, a real-time scoring engine that evaluates behavioral signals, historical patterns, and network consensus to assign a trust score in under 70ms.

Good behavior gets rewarded with faster, cheaper AI access. Risky behavior gets throttled, blocked, and priced higher.

## How it works

Sentinel operates in four stages:

| Stage       | What it does                                                                       |
| ----------- | ---------------------------------------------------------------------------------- |
| **Inspect** | Dual-model ML pipeline scans every prompt for injection, jailbreaks, and PII leaks |
| **Score**   | On-chain ERC-8004 reputation with two-speed decay lanes and network consensus      |
| **Enforce** | Block, challenge, or throttle based on trust tier                                  |
| **Price**   | Dynamic multipliers via multi-armed bandit optimization                            |

## Key concepts

- **Trust score**: A 0–100 integer assigned to each agent or user. Resets slowly for honest agents, decays fast for bad actors.
- **Trust tier**: Bucketed trust level (`trusted`, `standard`, `probation`, `blocked`) that determines price and rate-limit behavior.
- **Reputation entity**: A persistent identity (user ID, IP, device fingerprint) whose behavioral history compounds across sessions.

## Next steps

- [Quickstart](/guide/quickstart): Make your first API call in 5 minutes
- [Authentication](/guide/authentication): API keys and token scopes
- [Reputation API deep dive](/guide/reputation-api): Signal ingestion and scoring model
