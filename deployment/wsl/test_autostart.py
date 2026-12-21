"""Exercise the logon checker without access to Docker or live endpoints."""

import subprocess
from types import SimpleNamespace
from unittest.mock import Mock

import autostart as boot
import pytest


@pytest.fixture
def clock(monkeypatch):
    now = [0]
    monkeypatch.setattr(
        boot,
        "time",
        SimpleNamespace(
            monotonic=lambda: now[0],
            sleep=lambda delay: now.__setitem__(0, now[0] + delay),
        ),
    )
    monkeypatch.setattr(boot, "docker", Mock(side_effect=AssertionError))
    monkeypatch.setattr(boot, "endpoints_ready", Mock(return_value=True))
    monkeypatch.setattr(boot, "urlopen", Mock(side_effect=AssertionError))
    return now


def healthy():
    return {
        name: (name, "unless-stopped", {"Status": "running", "Error": ""})
        for name in boot.DEPENDENCIES
    }


def test_slow_desktop_then_delayed_login_and_brain(clock, monkeypatch):
    def inventory():
        if clock[0] < 1140:
            raise FileNotFoundError
        if clock[0] == 1140:
            raise subprocess.TimeoutExpired("docker", 35)
        return healthy()

    monkeypatch.setattr(boot, "inspect_project", inventory)
    monkeypatch.setattr(boot, "required_services", lambda _: set(boot.DEPENDENCIES))
    boot.endpoints_ready.side_effect = [False, True, True]
    from unittest.mock import MagicMock

    response = MagicMock()
    response.__enter__.return_value.status = 200
    boot.urlopen.side_effect = [OSError(), response]
    assert boot.wait_until_ready() == 0
    assert clock[0] == 1155
    boot.docker.assert_not_called()


@pytest.mark.parametrize("role", ["monitor", "monitor-snapshot", "eve", "database"])
def test_missing_service_is_not_ready(clock, monkeypatch, role):
    monkeypatch.setattr(boot, "required_services", lambda _: set(boot.DEPENDENCIES))
    services = healthy()
    del services[role]
    monkeypatch.setattr(boot, "inspect_project", lambda: services)
    assert boot.wait_until_ready(15) == 1
    assert clock[0] == 15
    boot.docker.assert_not_called()


def test_respect_manual_stop_and_order(clock, monkeypatch):
    monkeypatch.setattr(boot, "required_services", lambda _: set(boot.DEPENDENCIES))
    services = healthy()
    services["database"][2].update(Status="exited")
    services["game"][2].update(Status="exited", Error="mount unavailable")
    monkeypatch.setattr(boot, "inspect_project", lambda: services)
    assert boot.wait_until_ready(10) == 1
    boot.docker.assert_not_called()
    services["database"][2].update(Status="running")
    boot.docker.side_effect = None
    boot.docker.return_value.returncode = 0
    assert boot.wait_until_ready(5) == 1
    boot.docker.assert_called_once_with("start", "game")


def test_only_expected_services(clock):
    assert set(boot.DEPENDENCIES) == {
        "database",
        "game",
        "brain",
        "web",
        "eve",
        "monitor",
        "monitor-snapshot",
        "litellm",
        "litellm-decisions",
        "litellm-db",
        "litellm-redis",
    }


def test_ambiguous_service_rejected(clock):
    boot.docker.side_effect = [
        SimpleNamespace(returncode=0, stdout="a b"),
        SimpleNamespace(
            returncode=0, stdout='["game","a","always",{}]\n["game","b","always",{}]'
        ),
    ]
    with pytest.raises(ValueError, match="Ambiguous"):
        boot.inspect_project()


@pytest.mark.parametrize(
    "worker,optional",
    [
        ("openai 1", boot.GATEWAYS),
        ("native 0", boot.GATEWAYS),
        ("litellm 0", {"litellm-decisions"}),
        ("litellm 1", set()),
    ],
)
def test_gateway_requirements_follow_worker(clock, monkeypatch, worker, optional):
    from unittest.mock import MagicMock

    services = healthy()
    for role in optional:
        services[role][2].update(Status="exited", Error="mount failure")
    monkeypatch.setattr(boot, "inspect_project", lambda: services)
    boot.docker.side_effect = None
    boot.docker.return_value = SimpleNamespace(returncode=0, stdout=worker)
    response = MagicMock()
    response.__enter__.return_value.status = 200
    boot.urlopen.side_effect = [response]
    assert boot.required_services(services) == set(boot.DEPENDENCIES) - optional
    assert boot.wait_until_ready(10) == 0
    assert all(call.args[0] == "exec" for call in boot.docker.call_args_list)


@pytest.mark.parametrize(
    "worker,code,optional,probe",
    [
        ("openai 1", 0, boot.GATEWAYS, False),
        ("openai 0", 0, boot.GATEWAYS, False),
        ("native 0", 0, boot.GATEWAYS, False),
        ("litellm 0", 0, {"litellm-decisions"}, True),
        ("litellm 1", 0, set(), True),
        ("unknown", 0, set(), True),
        ("openai 1", 1, set(), True),
    ],
)
def test_monitors_preserve_required_services(worker, code, optional, probe):
    services = [{"service": "brain", "container": "active-worker", "state": "running"}]
    services += [
        {"service": name, "state": "exited"} for name in boot.GATEWAYS | {"game"}
    ]
    run = Mock(return_value=(worker + "\n", "", code))
    visible, enabled = boot.monitored_services(services, run)
    assert enabled is probe
    assert {s["service"] for s in visible} == (set(boot.GATEWAYS) - optional) | {
        "game",
        "brain",
    }
    assert run.call_args.args[0][2] == "active-worker"
    services[1].update(state="running", health="unhealthy")
    assert services[1] in boot.monitored_services(services, run)[0]
    assert boot.monitored_services(services[1:], run) == (services[1:], True)
