"""Tracing fault isolation invariants (F-brain-telemetry): no exception ever
raised inside a tracing hook can change the application outcome, the payload
encoder redacts trace identifiers and stays bounded for any input, and only
Exception (not BaseException) is swallowed."""

from unittest.mock import Mock

from property_generators import SeededCase, boundary_text

from canary_brain import tracing

REDACTED = "lens-trace-abc123DELTA"


def test_property_payload_redacts_trace_ids_and_stays_bounded_for_any_input():
    for seed in range(16):
        case = SeededCase(seed)
        blobs = [
            {
                "answer": REDACTED,
                "nested": {"deep": [REDACTED] * case.rng.randint(1, 5)},
            },
            boundary_text(case.rng, 400),
            {"tokens": ["lens-trace-", "lens-trace-x", "keep lens-trace-9Z_y"]},
            {"usage": {"input_tokens": case.rng.randint(0, 10**6)}},
            object(),
        ]
        for index, blob in enumerate(blobs):
            encoded = tracing.payload(blob)
            case.check(
                len(encoded) <= 262144,
                f"payload exceeded its 262144 bound for blob {index}: "
                f"{len(encoded)} chars",
            )
            case.check(
                REDACTED not in encoded,
                f"payload leaked the trace identifier in blob {index}",
            )
            case.check(
                "lens-trace-x" not in encoded and "lens-trace-9Z_y" not in encoded,
                f"payload leaked a trace token in blob {index}",
            )
        huge = "x" * 300000
        case.check(
            len(tracing.payload(huge)) <= 262144,
            "payload is unbounded for long strings",
        )


def test_property_capture_faults_never_change_the_application_outcome():
    fault_types = (
        RuntimeError,
        ValueError,
        KeyError,
        TimeoutError,
        ConnectionError,
        AssertionError,
    )
    for index, fault in enumerate(fault_types):
        case = SeededCase(index)
        span = Mock()
        span.set_attribute.side_effect = fault("tracing exploded")
        capture = tracing.Capture(span)
        # Application-side calls survive any tracing fault.
        capture.attribute("output.value", "anything")
        capture.output({"usage": {"input_tokens": 4}})
        capture.output({"answer": "resupply"})
        case.check(
            span.set_attribute.call_count >= 2,
            f"capture never reached the span for fault {fault.__name__}",
        )
        # A capture without a span is a no-op, never a crash.
        tracing.Capture(None).output({"usage": {"input_tokens": -1}})

    def guarded_application():
        span = Mock()
        span.set_attribute.side_effect = RuntimeError("tracing exploded")
        capture = tracing.Capture(span)
        capture.attribute("canary.bot.id", "7")
        capture.output({"answer": "resupply"})
        return "application-result"

    assert guarded_application() == "application-result", (
        "a tracing fault must not change the application result"
    )


def test_property_optional_wrapper_swallows_only_exceptions():
    for index, fault in enumerate((RuntimeError("x"), ValueError("y"), OSError("z"))):

        def explode(_fault=fault):
            raise _fault

        guarded = tracing._optional(explode)
        assert guarded() is None, f"tracing fault {fault} escaped the hook"

        def explode_base():
            raise KeyboardInterrupt

        still_fatal = tracing._optional(explode_base)
        try:
            still_fatal()
        except KeyboardInterrupt:
            pass
        else:
            assert False, (
                "a BaseException (KeyboardInterrupt) must not be swallowed by "
                "tracing fault isolation"
            )
