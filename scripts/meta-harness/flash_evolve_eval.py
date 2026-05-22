#!/usr/bin/env python3
"""
FlashEvolve-style bounded parallel evaluation for meta-harness.

Implements the Evaluate-stage overlap slice from FlashEvolve (arXiv:2605.08520):
multiple eval turns in flight with a concurrency cap, instead of strict serial
synchronization. Each result is tagged with ``pool_version`` (= candidate_id) for
future staleness guards when proposal/update stages are also async.

Does not implement full multi-stage queues or reflective patching — see
docs/company-os/ax-harness-evolution-stack.md.
"""

from __future__ import annotations

import asyncio
from typing import Any, Awaitable, Callable, TypeVar

T = TypeVar("T")

RunTurnFn = Callable[[int, dict[str, Any]], Awaitable[dict[str, Any]]]


async def run_eval_tasks_bounded(
    tasks: list[dict[str, Any]],
    *,
    run_turn: RunTurnFn,
    max_concurrency: int = 1,
    inter_task_delay_s: float = 0.0,
    pool_version: str = "",
) -> list[dict[str, Any]]:
    """
    Run eval tasks with at most ``max_concurrency`` turns in flight.

    When ``max_concurrency <= 1``, runs serially (preserves legacy pacing).
    """
    if not tasks:
        return []

    if max_concurrency <= 1:
        out: list[dict[str, Any]] = []
        for i, task in enumerate(tasks):
            if i > 0 and inter_task_delay_s > 0:
                await asyncio.sleep(inter_task_delay_s)
            row = await run_turn(i, task)
            if pool_version:
                row = {**row, "pool_version": pool_version}
            out.append(row)
        return out

    sem = asyncio.Semaphore(max_concurrency)

    async def _one(i: int, task: dict[str, Any]) -> tuple[int, dict[str, Any]]:
        async with sem:
            # Light stagger on worker start reduces thundering herd on cold APIs.
            if inter_task_delay_s > 0 and i > 0:
                await asyncio.sleep(inter_task_delay_s * (i % max_concurrency))
            row = await run_turn(i, task)
            if pool_version:
                row = {**row, "pool_version": pool_version}
            return i, row

    pairs = await asyncio.gather(*(_one(i, t) for i, t in enumerate(tasks)))
    pairs.sort(key=lambda x: x[0])
    return [r for _, r in pairs]
