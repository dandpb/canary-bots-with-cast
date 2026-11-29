local function exists(query)
	local result = db.storeQuery(query)
	if not result then
		return false
	end
	Result.free(result)
	return true
end

function onUpdateDatabase()
	logger.info("Reconciling the 15.25 schema")
	local columns = "SELECT 1 FROM information_schema.columns WHERE table_schema = DATABASE() AND "
	local indexes = "SELECT 1 FROM information_schema.statistics WHERE table_schema = DATABASE() AND table_name = 'accounts' AND "
	if not exists(columns .. "table_name = 'accounts' AND column_name = 'password' AND character_maximum_length >= 255 AND is_nullable = 'NO'") then
		assert(db.query("ALTER TABLE accounts MODIFY password VARCHAR(255) NOT NULL"))
	end
	for _, column in ipairs({ "email", "password" }) do
		local index = "accounts_" .. column
		if not exists(indexes .. "index_name = '" .. index .. "'") then
			assert(db.query("CREATE INDEX " .. index .. " ON accounts (" .. column .. ")"))
		end
	end
	if not exists("SHOW COLUMNS FROM players LIKE 'comment'") then
		assert(db.query("ALTER TABLE players ADD COLUMN comment VARCHAR(255) NOT NULL DEFAULT ''"))
	end
	if not exists("SHOW COLUMNS FROM players LIKE 'expert_pvp_mode'") then
		assert(db.query("ALTER TABLE players ADD COLUMN expert_pvp_mode TINYINT(1) UNSIGNED NOT NULL DEFAULT 0"))
	end
	if not exists(columns .. "table_name = 'players' AND column_name = 'onlinetime' AND data_type = 'bigint' AND column_type LIKE '%unsigned'") then
		assert(db.query("ALTER TABLE players MODIFY onlinetime BIGINT UNSIGNED NOT NULL DEFAULT 0"))
	end

	assert(db.query([[
		CREATE TABLE IF NOT EXISTS active_livestream_casters (
			caster_id INT NOT NULL PRIMARY KEY,
			livestream_status TINYINT(1) UNSIGNED NOT NULL DEFAULT 0,
			livestream_viewers INT UNSIGNED NOT NULL DEFAULT 0,
			CONSTRAINT active_livestream_casters_players_fk FOREIGN KEY (caster_id)
				REFERENCES players (id) ON DELETE CASCADE
		) ENGINE=InnoDB DEFAULT CHARSET=utf8
	]]))
	if exists(columns .. "table_name = 'active_livestream_casters' AND column_name IN ('livestream_status', 'livestream_viewers') AND column_type NOT LIKE '%unsigned'") then
		assert(db.query([[ALTER TABLE active_livestream_casters
			MODIFY livestream_status TINYINT(1) UNSIGNED NOT NULL DEFAULT 0,
			MODIFY livestream_viewers INT UNSIGNED NOT NULL DEFAULT 0]]))
	end
	if not exists([[SELECT 1 FROM information_schema.key_column_usage
		WHERE table_schema = DATABASE() AND table_name = 'active_livestream_casters'
		AND column_name = 'caster_id' AND referenced_table_name = 'players' AND referenced_column_name = 'id']]) then
		-- A stale live-status row for a deleted character cannot satisfy the foreign key.
		assert(db.query([[DELETE c FROM active_livestream_casters c LEFT JOIN players p ON p.id = c.caster_id WHERE p.id IS NULL]]))
		assert(db.query([[ALTER TABLE active_livestream_casters
			ADD CONSTRAINT active_livestream_casters_players_fk FOREIGN KEY (caster_id)
			REFERENCES players (id) ON DELETE CASCADE]]))
	end
	if db.tableExists("bot_chat_emissions") and not exists("SHOW COLUMNS FROM bot_chat_emissions LIKE 'text_hash'") then
		assert(db.query("ALTER TABLE bot_chat_emissions ADD COLUMN text_hash INT UNSIGNED NOT NULL DEFAULT 0"))
	end
	return true
end
