-- The browser does not run the native application exit handlers on tab close.
local function saveBrowserPreferences()
    if modules.game_interface and modules.game_interface.save then
        modules.game_interface.save()
    end
    if Keybind and Keybind.currentPreset then
        g_settings.setList('controls-presets', Keybind.presets)
        g_settings.setValue('controls-preset-current', Keybind.currentPreset)
        for _, configs in pairs(Keybind.configs) do
            for _, config in pairs(configs) do config:save() end
        end
    end
    if modules.game_actionbar and modules.game_actionbar.ApiJson then
        modules.game_actionbar.ApiJson.saveData()
    end
    g_settings.save()
    print('canary-web-preferences-saved')
end
local function queueBrowserSave()
    if not g_game.isOnline() or G.webSavePending then return end
    G.webSavePending = scheduleEvent(function()
        G.webSavePending = nil
        if g_game.isOnline() then saveBrowserPreferences() end
    end, 250)
end
connect(g_game, {
    onGameStart = function()
        scheduleEvent(queueBrowserSave, 750)
    end,
    onGameEnd = function()
        saveBrowserPreferences()
        scheduleEvent(saveBrowserPreferences, 150)
    end
})
connect(rootWidget, { onMouseRelease = queueBrowserSave })
G.webSaveTimer = cycleEvent(function()
    if g_game.isOnline() then saveBrowserPreferences() end
end, 2500)
