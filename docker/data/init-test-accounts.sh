# Sourced by the MariaDB entrypoint after the schema and bot seed files.
if [ "${CANARY_TEST_ACCOUNTS:-false}" = "true" ]; then
	docker_process_init_files /canary-test-data/01-test_account.sql /canary-test-data/02-test_account_players.sql
fi
