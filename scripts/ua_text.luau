--!strict
-- Українізатор: settings on VISE's shared Mods page (F7 / LB + RB).
-- The plugin (plugins/ua_text.asi) does the translating; this script only draws the page and
-- passes the choices to it over the event bus ("ua_text.set" / "ua_text.get" / "ua_text.state").
-- Labels are English: the UI kit's font atlas (VISE core/src/kit_atlas.cpp) has Latin glyphs only,
-- so Cyrillic would show as "?".

local UI = require("ui_kit")

local SUBTITLES = { "Original", "Ukrainian", "Both" }

local menu = UI.menu("Ukrainizer", {
    UI.toggle("Ukrainian interface", true, function(on)
        vise.events.emit("ua_text.set", { interface = if on then 1 else 0 })
    end, {
        id = "interface",
        desc = "Menus, hints, messages and in-game texts in Ukrainian. Off shows the original.",
    }),
    UI.choice("Subtitles", SUBTITLES, 3, function(_, index)
        vise.events.emit("ua_text.set", { subtitles = index - 1 })
    end, {
        id = "subtitles",
        desc = "Dialogue subtitles. Both shows the Ukrainian line with the original under it.",
    }),
    UI.info("Mark a wrong translation", "F8"),
})

vise.events.on("ua_text.state", function(state: any)
    if type(state) ~= "table" then
        return
    end
    if type(state.interface) == "number" then
        menu:set_value("interface", state.interface == 1)
    end
    if type(state.subtitles) == "number" then
        menu:set_value("subtitles", state.subtitles + 1)
    end
end)

UI.register("Ukrainizer", menu, {
    desc = "Ukrainian translation of the interface and subtitles. F8 marks a wrongly translated line.",
})

vise.events.emit("ua_text.get")
vise.on_tick(UI.tick)
