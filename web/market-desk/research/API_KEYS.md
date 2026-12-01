# API keys for Research Chat

Research Chat answers on an API key from three providers. The desk reads each key from one of two places.

| Provider | In the picker | Keychain item (service `research-chat`) | Environment variable | Model variable (default) |
| --- | --- | --- | --- | --- |
| Anthropic, Claude API | Model D | account `anthropic-api-key` | `ANTHROPIC_API_KEY` | `RESEARCH_ANTHROPIC_MODEL` (`claude-opus-5-5`) |
| OpenAI API | Model F | account `gpt-api-key` | `OPENAI_API_KEY` | `RESEARCH_GPT_MODEL` (`gpt-6.2-sol`) |
| xAI API (Grok) | Model G | account `grok-api-key` | `XAI_API_KEY` | `RESEARCH_GROK_MODEL` (`grok-4.7`) |

## Where to put a key: the page

Open a desk's page, choose **API keys…** in the model picker, paste the key into the provider's form and save. The desk writes it to the login Keychain of this Mac user (`secret-store.mjs`, service `research-chat`, accounts as above). From there:

- It never goes back to the page, into `provider-settings.json`, into a log or into the process environment. Codex, Claude and Grok, which the desk starts for plan answers, never see it.
- The desk that saved it uses it at once, with no restart. Any other desk run by the same Mac user, launchd or a terminal, reads it the next time it starts. Each desk reads a key from the Keychain once and keeps it.
- **Remove** in the same form deletes it.

A desk run under the test runner (`NODE_TEST_CONTEXT`) or with `RESEARCH_SECRET_STORE=file` keeps keys in `<desk home>/secrets/<account>.json` (mode 0600) instead.

## The other place: environment variables

A variable set in the desk's environment wins over a stored key. Keep keys out of the launchd plist: it is a plain file, and every program the desk starts inherits the variable.

## How readiness shows

`GET /<token>/provider-status` lists each provider with `ready` and `key`. `key` is `environment`, `stored` or `none`. A provider with no key is not ready and says `Needs a key`. A ready provider is added to the picker.

When a call fails, the answer says what went wrong:

- No key: `OpenAI API needs a key: save one under API keys, or set OPENAI_API_KEY`.
- Refused key (HTTP 401): `OpenAI API refused the key (HTTP 401): check it under API keys, or in OPENAI_API_KEY`. The provider's own text is left out, because providers repeat part of the key in it.
- Any other HTTP error gives the status and the provider's reason, with key-shaped text removed.

## Wire details

- Claude API: `POST https://api.anthropic.com/v1/messages` with `x-api-key` and `anthropic-version: 2026-10-21`. It also sends the server-side refusal fallback (`anthropic-beta: server-side-fallback-2026-07-01`, `fallbacks: "default"`), which `RESEARCH_ANTHROPIC_FALLBACKS=0` turns off. Since 2026-11-23 this is a plain `fetch`. The optional `@anthropic-ai/sdk` used before was installed on no desk, so a Claude key could never answer.
- OpenAI and xAI: `POST /v1/responses` with `Authorization: Bearer <key>` and `store: false`.
- `RESEARCH_ANTHROPIC_BASE_URL`, `RESEARCH_GPT_BASE_URL` and `RESEARCH_GROK_BASE_URL` change the address. Tests point them at a stand-in server (`web/research/tests/api-key-providers.test.mjs`, `web/market-desk/tests/research-api-key-providers-integration.test.mjs`).
