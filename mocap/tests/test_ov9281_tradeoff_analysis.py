from scripts.run_ov9281_tradeoff_analysis import practical_frontier


def test_practical_frontier_removes_meaningfully_dominated_point():
    rows = [
        {"configuration": "a", "error_mean_mm": 1.0, "accepted_updates_mean_hz": 100.0},
        {"configuration": "b", "error_mean_mm": 1.2, "accepted_updates_mean_hz": 90.0},
        {"configuration": "c", "error_mean_mm": 1.1, "accepted_updates_mean_hz": 120.0},
    ]
    assert practical_frontier(rows, 0.05) == ["a", "c"]


def test_practical_frontier_keeps_real_tradeoff():
    rows = [
        {"configuration": "accurate", "error_mean_mm": 1.0, "accepted_updates_mean_hz": 100.0},
        {"configuration": "fast", "error_mean_mm": 1.2, "accepted_updates_mean_hz": 130.0},
    ]
    assert practical_frontier(rows, 0.05) == ["accurate", "fast"]
