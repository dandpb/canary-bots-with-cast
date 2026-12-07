# Invariant counterexamples run in their own executable: each test here is a
# machine-checked statement about an implicit invariant, and a red test is a
# confirmed counterexample rather than noise in the canary_ut gate.
setup_test(canary_invariants unit/invariants)

# Counterexample tests reuse the fixtures and helpers of the area suites.
target_include_directories(canary_invariants PRIVATE ${CMAKE_SOURCE_DIR}/tests/unit)

target_sources(
    canary_invariants
    PRIVATE counterexamples_test.cpp
            lua_gate_test.cpp
)
