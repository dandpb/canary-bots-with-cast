-- Legacy manual 15.25 schema repair, retained for offline maintenance.
-- Current Canary runs data/migrations automatically. This script does not
-- change db_version or bot_schema_version. Stop Canary and back up first.

SET @db := DATABASE();

-- ---- 56: accounts.password width + email/password indexes -------------------
ALTER TABLE `accounts` MODIFY `password` VARCHAR(255) NOT NULL;

SET @s := IF((SELECT COUNT(*) FROM information_schema.statistics
               WHERE table_schema = @db AND table_name = 'accounts' AND index_name = 'accounts_email') = 0,
             'CREATE INDEX `accounts_email` ON `accounts` (`email`)', 'DO 0');
PREPARE st FROM @s; EXECUTE st; DEALLOCATE PREPARE st;

SET @s := IF((SELECT COUNT(*) FROM information_schema.statistics
               WHERE table_schema = @db AND table_name = 'accounts' AND index_name = 'accounts_password') = 0,
             'CREATE INDEX `accounts_password` ON `accounts` (`password`)', 'DO 0');
PREPARE st FROM @s; EXECUTE st; DEALLOCATE PREPARE st;

-- ---- 57: players.comment -----------------------------------------------------
SET @s := IF((SELECT COUNT(*) FROM information_schema.columns
               WHERE table_schema = @db AND table_name = 'players' AND column_name = 'comment') = 0,
             'ALTER TABLE `players` ADD COLUMN `comment` varchar(255) NOT NULL DEFAULT '''' AFTER `boss_points`', 'DO 0');
PREPARE st FROM @s; EXECUTE st; DEALLOCATE PREPARE st;

-- ---- 58: active_livestream_casters ------------------------------------------
CREATE TABLE IF NOT EXISTS `active_livestream_casters` (
	`caster_id` int(11) NOT NULL,
	`livestream_status` tinyint(1) UNSIGNED NOT NULL DEFAULT '0',
	`livestream_viewers` int(11) UNSIGNED NOT NULL DEFAULT '0',
	CONSTRAINT `active_livestream_casters_pk` PRIMARY KEY (`caster_id`),
	CONSTRAINT `active_livestream_casters_players_fk`
		FOREIGN KEY (`caster_id`) REFERENCES `players` (`id`)
		ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8;

-- A copy created by hand (July) has signed counters and no FK: align it.
ALTER TABLE `active_livestream_casters`
	MODIFY `livestream_status` tinyint(1) UNSIGNED NOT NULL DEFAULT '0',
	MODIFY `livestream_viewers` int(11) UNSIGNED NOT NULL DEFAULT '0';

SET @fk := (SELECT COUNT(*) FROM information_schema.table_constraints
             WHERE constraint_schema = @db AND table_name = 'active_livestream_casters'
               AND constraint_type = 'FOREIGN KEY');
SET @s := IF(@fk = 0,
             'DELETE c FROM `active_livestream_casters` c LEFT JOIN `players` p ON p.`id` = c.`caster_id` WHERE p.`id` IS NULL',
             'DO 0');
PREPARE st FROM @s; EXECUTE st; DEALLOCATE PREPARE st;
SET @s := IF(@fk = 0,
             'ALTER TABLE `active_livestream_casters` ADD CONSTRAINT `active_livestream_casters_players_fk` FOREIGN KEY (`caster_id`) REFERENCES `players` (`id`) ON DELETE CASCADE',
             'DO 0');
PREPARE st FROM @s; EXECUTE st; DEALLOCATE PREPARE st;

-- ---- 59: players.expert_pvp_mode ---------------------------------------------
SET @s := IF((SELECT COUNT(*) FROM information_schema.columns
               WHERE table_schema = @db AND table_name = 'players' AND column_name = 'expert_pvp_mode') = 0,
             'ALTER TABLE `players` ADD COLUMN `expert_pvp_mode` tinyint(1) UNSIGNED NOT NULL DEFAULT ''0'' AFTER `skulltime`', 'DO 0');
PREPARE st FROM @s; EXECUTE st; DEALLOCATE PREPARE st;

-- ---- bot_chat_emissions.text_hash (bot schema, not an upstream migration) ------
-- bot_chat.cpp writes it; the old 62.lua created the table without it. Added only when
-- the table exists and the column is missing (00_bot_schema.sql creates it on fresh installs).
SET @s := IF((SELECT COUNT(*) FROM information_schema.tables
               WHERE table_schema = @db AND table_name = 'bot_chat_emissions') = 1
             AND (SELECT COUNT(*) FROM information_schema.columns
               WHERE table_schema = @db AND table_name = 'bot_chat_emissions' AND column_name = 'text_hash') = 0,
             'ALTER TABLE `bot_chat_emissions` ADD COLUMN `text_hash` INT UNSIGNED NOT NULL DEFAULT 0 AFTER `channel_id`',
             'DO 0');
PREPARE st FROM @s; EXECUTE st; DEALLOCATE PREPARE st;
