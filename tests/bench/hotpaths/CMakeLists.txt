# Hot-path benchmarks and equivalence checks are registered here by the perf waves.
# Every case is a gtest TEST in the canary_bench executable.

# Spectator cache benchmark: Spectators::find under a dense, moving population.
target_sources(
    canary_bench
    PRIVATE spectators_bench.cpp
)
