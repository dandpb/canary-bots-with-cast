target_sources(
    canary_it
    PRIVATE rsa_it.cpp
)

# main.cpp enters the fixture root before running tests. Keep the fixture
# relocatable when the binary was built inside a separate build container.
target_compile_definitions(
    canary_it
    PRIVATE RSA_TEST_KEY="tests/fixture/security/key.pem"
)
