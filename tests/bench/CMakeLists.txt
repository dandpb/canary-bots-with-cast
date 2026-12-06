# Benchmarks and equivalence checks for hot paths.
#
# Timing cases print their numbers and never assert on wall-clock, so this gate
# cannot go red on a slow machine; run the binary with --bench to repeat each
# timing case many times. Equivalence cases are ordinary assertions.
setup_test(canary_bench bench)

# Benchmarks reuse the fixtures and helpers of the area suites.
target_include_directories(canary_bench PRIVATE ${CMAKE_SOURCE_DIR}/tests/unit)

add_subdirectory(navigation)
add_subdirectory(hotpaths)
