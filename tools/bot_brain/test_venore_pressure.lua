-- From the repository root, run with Lua 5.1 or LuaJIT. No server required.
local file = assert(io.open("tools/bot_brain/venore_pressure.lua"))
local source = file:read("*a")
file:close()
for _, emptyMana in ipairs({false, true}) do
for _, burst in ipairs({false, true}) do
    for _, rejected in ipairs({false, true}) do
        local p = { hp=2585, mana=350, writes=0, pos={x=33067,y=32167,z=7}, hits=0 }
        function p:getGuid() return 1 end
        function p:getHealth() return self.hp end
        function p:getMaxHealth() return 2585 end
        function p:getMana() return self.mana end
        function p:getMaxMana() return 800 end
        function p:getItemCount() return 0 end
        function p:getPosition() return self.pos end
        function p:getParty() end
        function p:teleportTo(pos) if not rejected then self.pos=pos end end
        function p:addMana(n) assert(self.pos.z==4) self.mana=math.min(800,self.mana+n) end
        function p:setHealth(hp)
            assert(self.pos.z==4 and self.writes==0, "early or duplicate HP write")
            self.writes=self.writes+1
            self.hp=hp
        end
        function p:addHealth(delta) self.hp=self.hp+delta self.hits=self.hits+1 end
        local boot = {interval=function(self,t) self.ms=t end, register=function() end}
        local now=0
        local env = setmetatable({
            GlobalEvent=function() return boot end,
            Player=function() return p end,
            systemTime=function() return now end,
            Position=function(x,y,z) return {x=x,y=y,z=z} end,
            Tile=function() end, print=function() end,
            result={getNumber=function() return 7 end,free=function() end},
            db={storeQuery=function() return 1 end,query=function() end}
        }, {__index=_G})
        local configured=source:gsub("pilotName,pilotGuid=nil,nil","pilotName,pilotGuid='test',1")
                               :gsub("4,30,true,false","4,30,true,"..tostring(burst))
        configured=configured:gsub("local emptyMana=false","local emptyMana="..tostring(emptyMana))
        setfenv(assert(loadstring(configured)),env)()
        assert(boot.ms==(burst and 100 or 200))
        for i=1,4 do boot.onThink() end
        if rejected then
            assert(p.hp==2585 and p.writes==0 and p.mana==350)
        else
            assert(p.pos.x==33073 and p.pos.y==32173 and p.hp==776)
            assert(p.mana==(emptyMana and 0 or 800))
            p.mana=42
            p.hp=p.hp+1000 -- a legal heal immediately after placement
            for i=1,24 do
                now=i*boot.ms
                boot.onThink()
                assert(p.hp==1776-104*p.hits and p.writes==1)
            end
            assert(p.hits==12 and p.mana==42)
        end
    end
end
end
print("8 checks passed for placement, initial mana, healing and damage")
