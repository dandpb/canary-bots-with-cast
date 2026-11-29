function onUpdateDatabase()
	local column = db.storeQuery("SHOW COLUMNS FROM `store_orders` WHERE `Field` = 'normal_coins_used'")
	if column then
		Result.free(column)
		return true
	end
	return db.query("ALTER TABLE `store_orders` ADD COLUMN `normal_coins_used` int unsigned NOT NULL DEFAULT 0 AFTER `amount`")
end
