from src.procmon import sensors


def _zones():
    class Zone:
        def __init__(self, current):
            self.current = current

    return {
        "coretemp": [Zone(38.0), Zone(42.0)],
        "pkg_temp": [Zone(47.0)],
        "acpitz": [Zone(28.0)],
        "bat": [Zone(30.0)],
        "disabled": [Zone(-42.0)],  # bogus readings ignored
    }


def _zones_no_cpu():
    class Zone:
        def __init__(self, current):
            self.current = current

    return {"acpitz": [Zone(30.0)], "bat": [Zone(31.0)]}


def test_linux_cpu_temp_picks_hottest_cpu_zone(monkeypatch):
    class FakePsutil:
        @staticmethod
        def sensors_temperatures():
            return _zones()

    monkeypatch.setattr(sensors, "psutil", FakePsutil)
    assert sensors._linux_cpu_temp() == 47.0  # pkg_temp is the hottest CPU zone


def test_linux_cpu_temp_no_cpu_hint_falls_back_to_any(monkeypatch):
    class FakePsutil:
        @staticmethod
        def sensors_temperatures():
            return _zones_no_cpu()

    monkeypatch.setattr(sensors, "psutil", FakePsutil)
    assert sensors._linux_cpu_temp() == 31.0


def test_linux_cpu_temp_missing_api(monkeypatch):
    class FakePsutil:
        pass  # no sensors_temperatures

    monkeypatch.setattr(sensors, "psutil", FakePsutil)
    assert sensors._linux_cpu_temp() is None