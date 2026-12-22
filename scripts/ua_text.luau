--!strict
-- Українізатор: settings on VISE's shared Mods page (F7 / LB + RB).
-- The plugin (plugins/ua_text.asi) does the translating; this script only draws the page and
-- passes the choices to it over the event bus ("ua_text.set" / "ua_text.get" / "ua_text.state").

local UI = require("ui_kit")

local SUBTITLES = { "Оригінал", "Українська", "Обидві мови" }

local menu = UI.menu("Українізатор", {
    UI.toggle("Інтерфейс українською", true, function(on)
        vise.events.emit("ua_text.set", { interface = if on then 1 else 0 })
    end, {
        id = "interface",
        desc = "Меню, підказки, повідомлення й тексти в грі українською. Вимкни, щоб побачити оригінал.",
    }),
    UI.choice("Субтитри", SUBTITLES, 3, function(_, index)
        vise.events.emit("ua_text.set", { subtitles = index - 1 })
    end, {
        id = "subtitles",
        desc = "Мова субтитрів у діалогах. «Обидві мови» показує український рядок і оригінал під ним.",
    }),
    UI.info("Позначити помилку", "F8"),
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

UI.register("Українізатор", menu, {
    desc = "Український переклад інтерфейсу та субтитрів. F8 — позначити неправильно перекладений рядок.",
})

vise.events.emit("ua_text.get")
vise.on_tick(UI.tick)
