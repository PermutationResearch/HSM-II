# predict-rlm — extended templates

Companion to `SKILL.md`. Copy into your package and adapt names.

## Full `get_hermes_lm` (YAML-based Hermes config)

```python
import os
import yaml
import dspy
from pathlib import Path


def get_hermes_config() -> dict:
    config_path = Path.home() / ".hermes" / "config.yaml"
    if config_path.exists():
        with open(config_path, encoding="utf-8") as f:
            return yaml.safe_load(f) or {}
    return {}


def get_hermes_lm() -> dspy.LM:
    config = get_hermes_config()
    model = config.get("model", {}).get("default", "openai/gpt-4o")
    base_url = config.get("model", {}).get("base_url", "") or ""
    lm_kwargs: dict = {}
    providers = config.get("providers", {})
    provider_prefix = None

    if base_url:
        for _name, provider_config in providers.items():
            provider_url = str(provider_config.get("api", ""))
            if base_url in provider_url or provider_url in base_url:
                api_key = provider_config.get("api_key")
                if api_key:
                    lm_kwargs["api_key"] = api_key
                break
        if "fireworks" in str(base_url).lower():
            lm_kwargs["base_url"] = base_url
        if "fireworks" in str(base_url).lower():
            provider_prefix = "fireworks"
        elif "openrouter" in str(base_url).lower():
            provider_prefix = "openrouter"
        elif "anthropic" in str(base_url).lower():
            provider_prefix = "anthropic"
        elif "openai" in str(base_url).lower():
            provider_prefix = "openai"

    if "api_key" not in lm_kwargs:
        if "fireworks" in str(base_url).lower() or str(model).startswith("openai/"):
            lm_kwargs["api_key"] = os.getenv("FIREWORKS_API_KEY")
        elif "openrouter" in str(base_url).lower() or str(model).startswith("openrouter/"):
            lm_kwargs["api_key"] = os.getenv("OPENROUTER_API_KEY")
        elif "anthropic" in str(base_url).lower():
            lm_kwargs["api_key"] = os.getenv("ANTHROPIC_API_KEY")

    has_provider_prefix = any(
        str(model).startswith(p + "/")
        for p in ["fireworks", "openrouter", "anthropic", "openai", "deepseek", "custom"]
    )
    if not has_provider_prefix:
        if "fireworks" in str(base_url).lower() or provider_prefix == "fireworks":
            model = f"openai/{model}"
        elif provider_prefix:
            model = f"{provider_prefix}/{model}"
        elif base_url:
            model = f"custom/{model}"
        else:
            model = f"openrouter/{model}"

    return dspy.LM(model=model, **lm_kwargs)
```

## Environment-only LM (Hermes-style env vars)

```python
import os
import dspy


def _get_hermes_lm_from_env() -> dspy.LM:
    model = os.getenv("HERMES_MODEL", "openai/gpt-4o")
    provider = os.getenv("HERMES_PROVIDER", "openrouter").lower()
    provider_configs = {
        "fireworks": {
            "api_key": os.getenv("FIREWORKS_API_KEY"),
            "base_url": "https://api.fireworks.ai/inference/v1",
        },
        "openrouter": {
            "api_key": os.getenv("OPENROUTER_API_KEY"),
            "base_url": "https://openrouter.ai/api/v1",
        },
        "anthropic": {"api_key": os.getenv("ANTHROPIC_API_KEY")},
        "openai": {"api_key": os.getenv("OPENAI_API_KEY")},
    }
    return dspy.LM(model=model, **provider_configs.get(provider, {}))
```

## Markdown report helpers (example domain)

Requires output models `DocumentAnalysis`, `FinancialItem`, `Entity` with fields used below — rename to your schema.

```python
from datetime import datetime
from typing import Literal


def _format_date_for_sorting(date_str: str) -> str:
    if len(date_str) == 10 and date_str[4] == "-" and date_str[7] == "-":
        return date_str
    formats = [
        "%Y-%m-%d",
        "%B %d, %Y",
        "%b %d, %Y",
        "%d %B %Y",
        "%d %b %Y",
        "%m/%d/%Y",
        "%d/%m/%Y",
    ]
    for fmt in formats:
        try:
            return datetime.strptime(date_str, fmt).strftime("%Y-%m-%d")
        except ValueError:
            continue
    return date_str


def _classify_financial_item(item: "FinancialItem") -> Literal[
    "operating_rates", "contract_terms", "insurance", "other"
]:
    desc_lower = item.description.lower()
    if any(
        term in desc_lower
        for term in ["parking", "daily", "monthly", "rate", "fee", "price"]
    ):
        return "operating_rates"
    if any(
        term in desc_lower
        for term in ["management fee", "security", "payment", "revenue", "interest"]
    ):
        return "contract_terms"
    if any(term in desc_lower for term in ["insurance", "coverage", "liability"]):
        return "insurance"
    return "other"


def _classify_entity(entity: "Entity") -> Literal[
    "organization", "person", "department", "role", "location", "other"
]:
    type_lower = entity.type.lower()
    name_lower = entity.name.lower()
    if "organization" in type_lower or any(
        t in name_lower for t in ["authority", "inc", "llc", "ltd", "company"]
    ):
        return "organization"
    if "person" in type_lower:
        return "person"
    if "department" in type_lower:
        return "department"
    if "role" in type_lower or any(
        t in name_lower for t in ["officer", "manager", "director", "ceo", "coordinator"]
    ):
        return "role"
    if "location" in type_lower or any(
        t in name_lower for t in ["airport", "terminal", "building"]
    ):
        return "location"
    return "other"


def generate_markdown_report(analysis: "DocumentAnalysis", title: str | None = None) -> str:
    lines: list[str] = []
    report_title = title or f"Analysis Report: {analysis.document_type}"
    lines.append(f"# {report_title}")
    lines.append("")
    lines.append("## Executive Overview")
    lines.append("")

    orgs = [e for e in analysis.entities if _classify_entity(e) == "organization"][:3]
    people = [e for e in analysis.entities if _classify_entity(e) == "person"][:2]

    if orgs:
        lines.append(
            f"**Procurement:** {orgs[0].name} seeking contractor for relevant services"
        )
    if analysis.summary:
        lines.append(f"**Scope:** {analysis.summary[:150]}...")

    start_dates = [
        d
        for d in analysis.key_dates
        if any(t in d.name.lower() for t in ["start", "effective", "commencement"])
    ]
    end_dates = [
        d
        for d in analysis.key_dates
        if any(t in d.name.lower() for t in ["end", "expiration"])
    ]
    if start_dates and end_dates:
        lines.append(f"**Term:** {start_dates[0].date} – {end_dates[0].date}")

    if people:
        contact = f"**Key Contact:** {people[0].name}"
        if people[0].context:
            contact += f" — {people[0].context[:100]}"
        lines.append(contact)

    lines.append("")

    if analysis.key_dates:
        lines.append("## Critical Deadlines & Mandatory Actions")
        lines.append("")
        sorted_dates = sorted(
            analysis.key_dates, key=lambda d: _format_date_for_sorting(d.date)
        )
        lines.append("| Date | Time | Event | Notes |")
        lines.append("|---|---:|---|---|")
        for date in sorted_dates:
            time_str = date.time or "—"
            notes = (
                date.context[:80] + "..."
                if date.context and len(date.context) > 80
                else (date.context or "")
            )
            is_critical = any(
                term in date.name.lower()
                for term in ["deadline", "mandatory", "due", "submission"]
            )
            date_display = f"**{date.date}**" if is_critical else date.date
            event_display = f"**{date.name}**" if is_critical else date.name
            lines.append(
                f"| {date_display} | {time_str} | {event_display} | {notes} |"
            )
        lines.append("")

    if analysis.financial_info:
        lines.append("## Financial Structure & Requirements")
        lines.append("")
        operating_rates = [
            f
            for f in analysis.financial_info
            if _classify_financial_item(f) == "operating_rates"
        ]
        contract_terms = [
            f
            for f in analysis.financial_info
            if _classify_financial_item(f) == "contract_terms"
        ]
        insurance = [
            f
            for f in analysis.financial_info
            if _classify_financial_item(f) == "insurance"
        ]
        if operating_rates:
            lines.append("### Operating Rates")
            lines.append("| Service | Rate | Notes |")
            lines.append("|---|---|---|")
            for item in operating_rates[:15]:
                amount = item.amount or "N/A"
                context = (
                    item.context[:60] + "..."
                    if item.context and len(item.context) > 60
                    else (item.context or "")
                )
                lines.append(f"| {item.description} | {amount} | {context} |")
            lines.append("")
        if contract_terms:
            lines.append("### Contract Financial Terms")
            for item in contract_terms:
                amount = f" **{item.amount}** " if item.amount else ""
                lines.append(f"> **{item.description}:**{amount}{item.context or ''}")
            lines.append("")
        if insurance:
            lines.append("### Insurance & Coverage Requirements")
            for item in insurance:
                amount = f" ({item.amount})" if item.amount else ""
                lines.append(
                    f"- **{item.description}**{amount}: {item.context or 'Required'}"
                )
            lines.append("")

    if analysis.entities:
        lines.append("## Key Entities & Contacts")
        lines.append("")
        orgs = [e for e in analysis.entities if _classify_entity(e) == "organization"]
        people = [e for e in analysis.entities if _classify_entity(e) == "person"]
        depts = [e for e in analysis.entities if _classify_entity(e) == "department"]
        if orgs:
            lines.append("### Organizations")
            for e in orgs[:10]:
                ctx = f" — {e.context[:100]}" if e.context else ""
                lines.append(f"- **{e.name}**{ctx}")
            lines.append("")
        if people:
            lines.append("### Contacts")
            for e in people[:10]:
                ctx = f" — {e.context[:100]}" if e.context else ""
                lines.append(f"- **{e.name}** ({e.type}){ctx}")
            lines.append("")
        if depts:
            lines.append("### Departments")
            for e in depts[:8]:
                lines.append(f"- {e.name}")
            lines.append("")

    lines.append("---")
    lines.append("")
    lines.append("*Generated by DocumentAnalyzer RLM*")
    lines.append(
        f"*Document Type: {analysis.document_type} | Pages: {analysis.page_count} | Confidence: {analysis.confidence}*"
    )
    return "\n".join(lines)
```

## Async host tool pattern

```python
import httpx


async def fetch_exchange_rate(currency: str, date: str) -> str:
    """Fetch the exchange rate for a currency on a given date.

    Args:
        currency: ISO currency code (e.g. EUR)
        date: YYYY-MM-DD

    Returns:
        Raw JSON text from the API response.
    """
    async with httpx.AsyncClient() as client:
        resp = await client.get(f"https://api.example.com/rates/{currency}/{date}")
        resp.raise_for_status()
        return resp.text
```

Register with `PredictRLM(..., tools={"fetch_exchange_rate": fetch_exchange_rate}, allowed_domains=["api.example.com"])`.
