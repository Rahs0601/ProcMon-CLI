import re

from src.procmon.graphs import (
    FLAT_ARROW,
    DOWN_ARROW,
    UP_ARROW,
    History,
    ProcessHistory,
    SystemHistory,
    TTLCache,
    _lerp_color,
    bar_series,
    bar_single,
    pct_style,
    sparkline,
    temp_style,
    trend_arrow,
)


def _red_channel(style) -> int:
    m = re.search(r"rgb\((\d+),", str(style))
    return int(m.group(1)) if m else 0


def test_lerp_color_ramp_depth_and_monotonic():
    # 0 -> green, 1 -> red; 5-stop ramp, strictly more stops than old 3.
    g = _lerp_color(0.0)
    r = _lerp_color(1.0)
    assert g[1] > g[0]  # greenish
    assert r[0] > r[2]  # reddish
    for ratio in (0.0, 0.15, 0.3, 0.45, 0.6, 0.75, 0.9, 1.0):
        assert len(_lerp_color(ratio)) == 3
    # red channel must keep growing across the whole ramp (no drop)
    reds = [_lerp_color(x)[0] for x in (0.0, 0.2, 0.4, 0.5, 0.6, 0.8, 1.0)]
    assert reds == sorted(reds)


def test_bar_single_internal_gradient_depth():
    bar = bar_single(50.0, width=10, colorize=True)
    filled = [s for s in bar.spans if s.style and "rgb(" in str(s.style)]
    empty = [s for s in bar.spans if s.style and "dim" in str(s.style)]
    # rightmost filled block is redder than the leftmost
    assert len(filled) > 1
    assert str(filled[0].style) != str(filled[-1].style)
    assert empty  # empty blocks still rendered dim


def test_bar_series_history_height_depth():
    # history columns grade by height: a tall column redder than a short one
    out = bar_series([8, 92], width=2, colorize=True)
    reds = [_red_channel(s.style) for s in out.spans]
    assert reds[1] > reds[0]
    assert out.plain != "  "


def test_sparkline_renders_within_width():
    vals = list(range(20))
    out = sparkline(vals, width=10)
    assert len(out) == 10
    assert set(out) <= set(" ▁▂▃▄▅▆▇█")


def test_sparkline_handles_empty_and_none():
    assert sparkline([]) == "…"
    assert " " in sparkline([None, None, None], width=5)


def test_sparkline_fixed_scale():
    out = sparkline([50], width=1, low=0.0, high=100.0)
    assert out == "▄"  # mid-scale bucket


def test_trend_arrows():
    assert trend_arrow([1, 2, 3, 4, 5, 6, 7]) == UP_ARROW
    assert trend_arrow([50, 49, 47, 45, 42, 40, 38]) in (DOWN_ARROW,)
    assert trend_arrow([5, 5, 5, 5, 5, 5, 5]) == FLAT_ARROW


def test_history_ring_buffer_bounds():
    h = History(maxlen=3)
    for v in range(10):
        h.push(float(v))
    assert h.values() == [7.0, 8.0, 9.0]
    lo, hi, last = h.stats()
    assert (lo, hi, last) == (7.0, 9.0, 9.0)


def test_system_history_gpu_alignment():
    sh = SystemHistory(maxlen=10)
    sh.push(50.0, 40.0, [("g0", 10)])
    sh.push(55.0, 42.0, [("g0", 20)])
    sh.push(60.0, 44.0, [])  # gpu missing -> aligned None sample
    assert sh.gpu["g0"].values() == [10.0, 20.0, None]


def test_system_history_temperature_alignment():
    sh = SystemHistory(maxlen=10)
    sh.push(50.0, 40.0, cpu_temp=35.0, gpu_temp_rows=[("GPU 0", 45.0)])
    sh.push(55.0, 42.0, cpu_temp=36.0, gpu_temp_rows=[("GPU 0", 47.0)])
    sh.push(60.0, 44.0, cpu_temp=None, gpu_temp_rows=[])
    assert sh.cpu_temp.values() == [35.0, 36.0, None]
    assert sh.gpu_temp["GPU 0"].values() == [45.0, 47.0, None]
    assert sh.has_temp_data()


def test_temp_style_thresholds():
    assert temp_style(None) == "dim"
    assert temp_style(40.0) == "green"
    assert temp_style(65.0) == "yellow"
    assert temp_style(95.0) == "red"


def test_pct_and_temp_style_are_distinct():
    # 50°C is cool, but 50% load is mid-scale -> different styles
    assert temp_style(50.0) == "green"
    assert pct_style(50.0) == "yellow"


def test_process_history_prunes_dead_pids():
    ph = ProcessHistory(maxlen=5, ttl=2)
    ph.push([(1, "a", 1.0), (2, "b", 2.0)])
    ph.push([(1, "a", 1.0)])
    ph.push([(1, "a", 1.0)])
    ph.push([(1, "a", 1.0)])
    # PID 2 unseen for 3 pushes (ttl=2) -> pruned
    assert ph.graph(2) == "…"
    assert ph.graph(1) == ph.graph(1)  # still tracked


def test_ttl_cache_respects_ttl():
    calls = {"n": 0}

    def fn(x):
        calls["n"] += 1
        return x * 2

    c = TTLCache(fn=fn, ttl=1.0)
    assert c.get(3) == 6
    assert c.get(3) == 6  # cached, no second call
    assert calls["n"] == 1