"""Tests for serial_bus.py — status parsing and port enumeration logic.

These test the pure parsing functions (no real serial hardware needed).
"""
from mocap_studio.serial_bus import parse_status, StatusResponse, NodeSession


class TestParseStatus:
    def test_master_status(self):
        """MASTER nodes print role + node_id, no clock model line."""
        raw = "role=MASTER node_id=0"
        s = parse_status(raw)
        assert s.role == "MASTER"
        assert s.node_id == 0
        assert s.model_valid is False
        assert s.drift_ppm is None

    def test_initiator_with_model(self):
        """INITIATOR nodes also print the clock model summary line."""
        raw = (
            "role=INITIATOR node_id=1\n"
            "model: valid=1 rev=2307 inliers=56/64 drift_ppm=-8.435 "
            "resid_ns_std=3.41 resid_ns_max=14.76 r2=1.000000 rtt_med_ns=9.4"
        )
        s = parse_status(raw)
        assert s.role == "INITIATOR"
        assert s.node_id == 1
        assert s.model_valid is True
        assert s.drift_ppm == -8.435
        assert s.resid_ns_std == 3.41
        assert s.resid_ns_max == 14.76
        assert s.r2 == 1.000000
        assert s.rtt_med_ns == 9.4

    def test_unsynced_initiator(self):
        """A freshly-flashed initiator with no FTM sessions yet."""
        raw = (
            "role=INITIATOR node_id=2\n"
            "model: valid=0 rev=0 inliers=0/0 drift_ppm=0.000 "
            "resid_ns_std=0.00 resid_ns_max=0.00 r2=0.000000 rtt_med_ns=0.0"
        )
        s = parse_status(raw)
        assert s.role == "INITIATOR"
        assert s.node_id == 2
        assert s.model_valid is False
        assert s.r2 == 0.0

    def test_non_ftmcs_device(self):
        """A device NOT running ftm_clocksync returns garbage, not a status."""
        raw = "50%B\r\n50%R\r\n"
        s = parse_status(raw)
        assert s.role == "UNKNOWN"
        assert s.node_id is None
        assert s.model_valid is False

    def test_garbage_input(self):
        s = parse_status("")
        assert s.role == "UNKNOWN"
        assert s.node_id is None


class TestCleanResponse:
    """The static _clean_response strips echo + prompt from raw bytes."""

    def test_strips_echoed_command_and_prompt(self):
        raw = b"status\r\nrole=MASTER node_id=0\r\nftmcs> "
        cleaned = NodeSession._clean_response("status", raw)
        assert "role=MASTER node_id=0" in cleaned
        assert "status" not in cleaned  # echoed command removed
        assert "ftmcs>" not in cleaned   # prompt removed

    def test_handles_prompt_without_echo(self):
        raw = b"role=INITIATOR node_id=1\nftmcs>"
        cleaned = NodeSession._clean_response("status", raw)
        assert "role=INITIATOR" in cleaned
        assert "ftmcs>" not in cleaned
