#!/usr/bin/env python3
"""Tests for flash_evolve_eval bounded parallel runner."""

from __future__ import annotations

import asyncio
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from flash_evolve_eval import run_eval_tasks_bounded


class FlashEvolveEvalTests(unittest.TestCase):
    def test_serial_preserves_order(self) -> None:
        async def run() -> None:
            seen: list[str] = []

            async def turn(_i: int, task: dict) -> dict:
                seen.append(task["label"])
                return {"label": task["label"]}

            tasks = [{"label": "a"}, {"label": "b"}, {"label": "c"}]
            out = await run_eval_tasks_bounded(
                tasks,
                run_turn=turn,
                max_concurrency=1,
                pool_version="cand_01",
            )
            self.assertEqual(seen, ["a", "b", "c"])
            self.assertEqual([r["label"] for r in out], ["a", "b", "c"])
            self.assertTrue(all(r.get("pool_version") == "cand_01" for r in out))

        asyncio.run(run())

    def test_parallel_bounded(self) -> None:
        async def run() -> None:
            inflight = 0
            peak = 0

            async def turn(_i: int, task: dict) -> dict:
                nonlocal inflight, peak
                inflight += 1
                peak = max(peak, inflight)
                await asyncio.sleep(0.05)
                inflight -= 1
                return {"label": task["label"]}

            tasks = [{"label": f"t{i}"} for i in range(6)]
            out = await run_eval_tasks_bounded(
                tasks,
                run_turn=turn,
                max_concurrency=2,
                inter_task_delay_s=0,
            )
            self.assertEqual(len(out), 6)
            self.assertEqual(peak, 2)
            self.assertEqual([r["label"] for r in out], [f"t{i}" for i in range(6)])

        asyncio.run(run())


if __name__ == "__main__":
    unittest.main()
