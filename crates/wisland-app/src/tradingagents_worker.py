# -*- coding: utf-8 -*-
"""Run TradingAgents in its own Python environment and return a research report."""
from __future__ import annotations

import contextlib
import datetime as dt
import json
import sys
import tempfile
from pathlib import Path


def _analyze(symbol: str, date: str, graph_type, build_config) -> dict:
    with tempfile.TemporaryDirectory(prefix="wisland-research-") as folder:
        workspace = Path(folder)
        config = build_config()
        config.update(output_language="Simplified Chinese", checkpoint_enabled=False,
                      results_dir=str(workspace / "reports"),
                      memory_log_path=str(workspace / "research_memory.md"))
        graph = graph_type(selected_analysts=("market", "news", "fundamentals"), config=config)
        state, _ = graph.propagate(symbol, date)
    risk = state.get("risk_debate_state") or {}
    sections = {
        "summary": state.get("final_trade_decision") or state.get("investment_plan"),
        "market": state.get("market_report"),
        "news": state.get("news_report"),
        "fundamentals": state.get("fundamentals_report"),
        "risk": risk.get("current_conservative_response") or risk.get("conservative_history"),
    }
    return {name: text.strip()[:16000] for name, text in sections.items()
            if isinstance(text, str) and text.strip()}


def main() -> None:
    with contextlib.redirect_stdout(sys.stderr):
        try:
            from dotenv import load_dotenv

            load_dotenv(Path.cwd() / ".env")
            sys.path.insert(0, str(Path.cwd()))
            from tradingagents.default_config import build_default_config
            from tradingagents.graph.trading_graph import TradingAgentsGraph
        except ImportError:
            result = {"error": "dependencies"}
        else:
            try:
                symbol, date = sys.argv[1:]
                date = min(date, dt.date.today().isoformat())
                sections = _analyze(symbol, date, TradingAgentsGraph, build_default_config)
                result = {"symbol": symbol, "date": date, "sections": sections}
            except Exception:
                result = {"error": "analysis"}
    print(json.dumps(result))


if __name__ == "__main__":
    main()
