-- Shared walker for data/items/appearances.dat (the client asset catalogue).
--
-- The file is a protobuf Appearances message: repeated Appearance object = 1
-- (tag 0x0a), outfit = 2 (0x12), effect = 3 (0x1a), missile = 4 (0x22). The
-- server's item registry (Items::loadFromProtobuf, src/items/items.cpp:157)
-- iterates ONLY the object section, so this walker parses field-1 records
-- until the first non-0x0a record tag -- never resynchronizing inside later
-- sections. Inside each record it reads field 1 (0x08, varint id) and field
-- 4 (0x22, length-prefixed name bytes; Appearance.name in
-- src/protobuf/appearances.proto).
--
-- Returns collect(root), a table with:
--   ids       set of object ids
--   names     set of lowercased object names
--   idCount / nameCount  cardinalities (walker sanity guards)
--
-- Works on Lua 5.1 and LuaJIT (no bit operators; varints via arithmetic).

local function varintAt(data, start)
	local result, shift, byte = 0, 0
	while true do
		byte = data:byte(start)
		if not byte then
			return nil
		end
		result = result + (byte % 128) * 2 ^ shift
		start = start + 1
		if byte < 128 then
			return result
		end
		shift = shift + 7
		if shift > 42 then
			return nil
		end
	end
end

local function collect(root)
	local file = assert(io.open(root .. "/data/items/appearances.dat", "rb"))
	local data = file:read("*a")
	file:close()

	local ids = {}
	local names = {}
	local idCount, nameCount = 0, 0
	local pos = 1
	while pos <= #data do
		if data:byte(pos) ~= 0x0a then
			break -- object section ended; outfit/effect/missile sections follow
		end
		local length = varintAt(data, pos + 1)
		if not length then
			break
		end
		local bodyStart = pos + 2
		while data:byte(bodyStart - 1) and data:byte(bodyStart - 1) >= 128 do
			bodyStart = bodyStart + 1
		end
		local bodyEnd = bodyStart + length -- first byte AFTER the record body
		local cursor = bodyStart
		while cursor < bodyEnd do
			local tag = data:byte(cursor)
			local wire = tag % 8
			if wire == 0 then
				local value = varintAt(data, cursor + 1)
				if not value then
					break
				end
				if tag == 0x08 and value > 0 and not ids[value] then
					ids[value] = true
					idCount = idCount + 1
				end
				local nextCursor = cursor + 1
				while data:byte(nextCursor) and data:byte(nextCursor) >= 128 do
					nextCursor = nextCursor + 1
				end
				cursor = nextCursor + 1
			elseif wire == 2 then
				local fieldLength = varintAt(data, cursor + 1)
				if not fieldLength then
					break
				end
				local nextCursor = cursor + 1
				while data:byte(nextCursor) and data:byte(nextCursor) >= 128 do
					nextCursor = nextCursor + 1
				end
				local dataStart = nextCursor + 1
				if tag == 0x22 and dataStart + fieldLength <= bodyEnd then
					local name = data:sub(dataStart, dataStart + fieldLength - 1)
					if #name > 0 then
						local lower = name:lower()
						if not names[lower] then
							names[lower] = true
							nameCount = nameCount + 1
						end
					end
				end
				cursor = dataStart + fieldLength
			else
				break
			end
		end
		pos = bodyEnd
	end
	return { ids = ids, names = names, idCount = idCount, nameCount = nameCount }
end

return {
	collect = collect,
}
