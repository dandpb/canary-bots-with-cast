-- Isolated QA only. Keep outside the live datapack. The runner supplies
-- the private pilot identity and pressure profile before building the image.
local pilotName,pilotGuid=nil,nil
local rate,initial,empty,burst=4,30,true,false
assert(pilotName and pilotGuid and (rate==2 or rate==3 or rate==4) and (initial==30 or initial==55))
local emptyMana=false
local boot=GlobalEvent("PressureSeven")
local starts={{33072,32170},{33072,32171},{33072,32172},{33073,32170},{33073,32171},{33073,32172},{33073,32173}}
local slots={{33073,32169,4},{33073,32170,4},{33074,32170,4},{33075,32168,3}}
local potions={266,268,236,237,238,239,7642,7643,23373,23374,23375}
local seq,ticks,started,live,blocked=0,0,0,false,false
local spawned={}
local function at(p) return p.x..","..p.y..","..p.z end
local function stock(p,drain)
    local sum=0
    for _,k in ipairs(potions) do
        local n=p:getItemCount(k)
        if n>0 and drain then
            print("[EXT] drained="..seq.." item="..k.." count="..n)
            p:removeItem(k,n)
            n=p:getItemCount(k)
        end
        sum=sum+n
    end
    return sum
end
local function removeGuards()
    for _,mid in ipairs(spawned) do
        local m=Monster(mid)
        if m and m:getName()=="Elf" then m:remove() end
    end
    spawned={}
    blocked=false
    print("[EXT] release="..seq.." ms="..(systemTime()-started))
end
local function guard(p)
    local mask=0
    for j,v in ipairs(slots) do
        local b=Position(v[1],v[2],v[3])
        local tile=Tile(b)
        if tile and tile:getGround() and not tile:getTopCreature() then
            local m=Game.createMonster("Elf",b,false,false)
            if m then
                if at(m:getPosition())==at(b) then
                    m:setMoveLocked(true)
                    table.insert(spawned,m:getId())
                    if b.z==4 then m:addTarget(p,true) m:selectTarget(p) end
                    print("[EXT] block="..seq.." at="..at(b).." t="..ticks)
                else m:remove() end
            end
        end
        local c=tile and tile:getTopCreature()
        if c and c:isMonster() then mask=mask+2^(j-1) end
    end
    return mask
end
local function report(p,ms,mask,hit,prev)
    print("[EXT] id="..seq.." t="..ticks.." ms="..ms.." at="..at(p:getPosition()).." hp="..p:getHealth().."/"..p:getMaxHealth().." mana="..p:getMana().." pots="..stock(p,false).." mask="..math.floor(mask).." hit="..hit.." prev="..prev)
end
function boot.onThink(interval)
    ticks=ticks+1
    local p=Player(pilotName)
    if live then
        local ms=systemTime()-started
        if blocked and ms>=12000 then removeGuards() end
        if not p or p:getGuid()~=pilotGuid or p:getHealth()<=0 then
            print("[EXT] missing="..seq.." ms="..ms)
            if blocked then removeGuards() end
            live=false
            return true
        end
        local mask=blocked and guard(p) or 0
        local pulse=(not burst and ticks<=12) or (burst and (ticks<=6 or (ticks>=14 and ticks<=24 and ticks%2==0)))
        local hit=pulse and math.ceil(rate*p:getMaxHealth()/100) or 0
        local prev=p:getHealth()
        if hit>0 then p:addHealth(-hit) end
        report(p,ms,mask,hit,prev)
        if ms>=20500 or p:getHealth()<=0 then
            if blocked then removeGuards() end
            live=false
        end
        return true
    end
    if not p or p:getGuid()~=pilotGuid or p:getHealth()<=0 or p:getParty() then return true end
    if ticks%4~=0 then return true end
    local q=db.storeQuery("SELECT id,origin_id FROM qa_pressure WHERE done=0 ORDER BY id LIMIT 1")
    if not q then return true end
    seq=result.getNumber(q,"id")
    local n=result.getNumber(q,"origin_id")
    result.free(q)
    db.query("UPDATE qa_pressure SET done=1 WHERE id="..seq)
    if not starts[n] then return true end

    -- One callback, one HP write. Never expose the bot to low health
    -- downstairs or reset a heal while the real cooldown keeps running.
    local src=Position(starts[n][1],starts[n][2],4)
    print("[EXT] prep="..seq.." n="..n.." stock="..stock(p,false))
    p:teleportTo(src)
    if at(p:getPosition())~=at(src) then print("[EXT] placement rejected "..seq) return true end
    -- A single initial condition. Native regeneration and potions stay enabled.
    p:addMana(emptyMana and -p:getMana() or p:getMaxMana())
    if empty then stock(p,true) end
    p:setHealth(math.ceil(initial*p:getMaxHealth()/100))
    started=systemTime()
    ticks=0
    live=true
    blocked=true
    report(p,0,guard(p),0,p:getHealth())
    return true
end
boot:interval(burst and 100 or 200)
boot:register()
