-- These standalone suites execute assertions immediately. In-server suites
-- return a function and must run in the game harness instead.
local script = assert(arg[1])
arg = { [0] = script }
local original, checks = assert, 0
function assert(...)
    checks = checks + 1
    return original(...)
end
local result = dofile(script)
if type(result) == "function" or checks == 0 then
    error("no assertion receipt from " .. script)
end
io.write("assertions executed: ", checks, "\n")
