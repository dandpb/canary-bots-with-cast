# Property tests run in their own executable so that a red property cannot hide
# among the example-based regressions of canary_ut.
setup_test(canary_props unit/properties)

# Property tests reuse the fixtures and helpers of the area suites.
target_include_directories(canary_props PRIVATE ${CMAKE_SOURCE_DIR}/tests/unit)
