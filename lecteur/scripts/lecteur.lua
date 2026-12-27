-- Notre lecteur : gros bouton lecture, barre en verre, forme d'onde pour les sons.
local utils = require "mp.utils"

if mp.get_property_native("wid", -1) ~= -1 then return end -- pas sur le fond d'écran animé

local CHOCO = "C:\\ProgramData\\chocolatey\\bin\\ffmpeg.exe"
local FFMPEG = utils.file_info(CHOCO) and CHOCO or "ffmpeg"
local BARS = 96
local ov = mp.create_osd_overlay("ass-events")
local hits, peaks = {}, nil
-- Interface cachée pendant la lecture (bouton œil ou touche H) ; hint : rappel à afficher, puis son heure.
local masked, hint = false, nil
local drag, moved, mouse = nil, mp.get_time(), { x = -1, y = -1 }

-- Couleurs ASS : bleu, vert, rouge
local WHITE, INK, PANEL, ACCENT, GROUND = "FFFFFF", "1A1716", "2A2320", "FFA85C", "1B1615"

local function is_audio()
    for _, t in ipairs(mp.get_property_native("track-list", {})) do
        if t.type == "video" and not t.albumart and not t.image then return false end
        if t.type == "video" and t.image and not t.albumart then return false end
    end
    return true
end

local function clock(s)
    s = math.max(0, math.floor(s or 0))
    if s >= 3600 then return string.format("%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60) end
    return string.format("%d:%02d", s / 60, s % 60)
end

---------------------------------------------------------------- dessin
local ass = {}

local function alpha(a) return string.format("%02X", 255 - math.floor(math.max(0, math.min(1, a)) * 255)) end

local function box(x, y, w, h, r, color, a)
    r = math.min(r, w / 2, h / 2)
    local k = r * 0.45
    ass[#ass + 1] = string.format(
        "{\\an7\\pos(0,0)\\bord0\\shad0\\1c&H%s&\\1a&H%s&\\p1}m %d %d l %d %d b %d %d %d %d %d %d l %d %d b %d %d %d %d %d %d l %d %d b %d %d %d %d %d %d l %d %d b %d %d %d %d %d %d{\\p0}",
        color, alpha(a),
        x + r, y, x + w - r, y, x + w - k, y, x + w, y + k, x + w, y + r,
        x + w, y + h - r, x + w, y + h - k, x + w - k, y + h, x + w - r, y + h,
        x + r, y + h, x + k, y + h, x, y + h - k, x, y + h - r,
        x, y + r, x, y + k, x + k, y, x + r, y)
end

local function text(x, y, s, size, color, a, an, font)
    s = s:gsub("\\", "\\\226\129\160"):gsub("{", "\\{")
    ass[#ass + 1] = string.format("{\\an%d\\pos(%d,%d)\\bord0\\shad0\\fn%s\\fs%d\\1c&H%s&\\1a&H%s&}%s",
        an or 5, x, y, font or "Segoe UI", size, color, alpha(a), s)
end

local function icon(x, y, code, size, color, a) text(x, y, code, size, color, a, 5, "Segoe Fluent Icons") end

local function over(x, y, w, h) return mouse.x >= x and mouse.x < x + w and mouse.y >= y and mouse.y < y + h end

local function hit(x, y, w, h, act) hits[#hits + 1] = { x = x, y = y, w = w, h = h, act = act } end

local function draw()
    local W, H = mp.get_osd_size()
    if not W or W < 10 then return end
    local s = math.max(1, mp.get_property_number("display-hidpi-scale", 1))
    s = math.min(s, W / 420, H / 300)
    ov.res_x, ov.res_y = W, H
    ass, hits = {}, {}

    local audio = is_audio()
    local paused = mp.get_property_bool("pause")
    local pos = mp.get_property_number("time-pos", 0)
    local len = mp.get_property_number("duration", 0)
    local frac = len > 0 and math.min(1, pos / len) or 0
    local volume = mp.get_property_number("volume", 100)
    local muted = mp.get_property_bool("mute")

    -- Vidéo : les commandes s'effacent quand on ne bouge plus.
    local idle = mp.get_time() - moved
    local show = (audio or paused or drag) and 1 or masked and 0 or math.max(0, math.min(1, (2.4 - idle) / 0.35))
    mp.set_property("cursor-autohide", show > 0 and "no" or masked and "1000" or "always")

    local ph = 84 * s
    local px, py, pw = 16 * s, H - ph - 14 * s + (1 - show) * 16 * s, W - 32 * s

    if audio then
        box(0, 0, W, H, 0, GROUND, 1)
        local top = math.max(18 * s, H * 0.09)
        local side = math.min(96 * s, H * 0.22)
        box(W / 2 - side / 2, top, side, side, 24 * s, ACCENT, 1)
        icon(W / 2, top + side / 2, "\238\163\150", side * 0.5, INK, 1) -- note de musique
        local name = mp.get_property("media-title", "")
        if #name > 64 then name = name:sub(1, 62) .. "..." end
        text(W / 2, top + side + 24 * s, name, 19 * s, WHITE, 0.96)
        text(W / 2, top + side + 46 * s, "Audio  \194\183  " .. clock(len), 13 * s, WHITE, 0.5)

        -- Forme d'onde : ce qui est joué est coloré ; un clic avance.
        local wx, ww = W * 0.08, W * 0.84
        local wy = top + side + 66 * s
        local wh = math.max(30 * s, py - wy - 74 * s)
        local step = ww / BARS
        for i = 1, BARS do
            local v = peaks and peaks[i] or 0.06
            local bh = math.max(3 * s, v * wh)
            local played = (i - 0.5) / BARS <= frac
            box(wx + (i - 1) * step, wy + (wh - bh) / 2, step * 0.62, bh, step * 0.31, played and ACCENT or WHITE, played and 1 or 0.24)
        end
        hit(wx, wy, ww, wh, { kind = "seek", x = wx, w = ww })

        local cy = py - 36 * s
        local r = 30 * s
        local hot = over(W / 2 - r, cy - r, 2 * r, 2 * r)
        box(W / 2 - r, cy - r, 2 * r, 2 * r, r, WHITE, hot and 1 or 0.92)
        icon(W / 2 + (paused and 2 * s or 0), cy, paused and "\238\157\168" or "\238\157\169", 24 * s, INK, 1)
        hit(W / 2 - r, cy - r, 2 * r, 2 * r, { kind = "pause" })
        for _, b in ipairs({ { -76, "-10 s", -10 }, { 76, "+10 s", 10 } }) do
            local x = W / 2 + b[1] * s
            local q = 20 * s
            box(x - q, cy - q, 2 * q, 2 * q, q, WHITE, over(x - q, cy - q, 2 * q, 2 * q) and 0.2 or 0.08)
            text(x, cy, b[2], 13 * s, WHITE, 0.95)
            hit(x - q, cy - q, 2 * q, 2 * q, { kind = "jump", by = b[3] })
        end
    elseif show > 0 then
        local r = 46 * s
        local cy = H / 2
        if paused or over(W / 2 - r, cy - r, 2 * r, 2 * r) or idle < 2.4 then
            local hot = over(W / 2 - r, cy - r, 2 * r, 2 * r)
            box(W / 2 - r, cy - r, 2 * r, 2 * r, r, PANEL, (hot and 0.86 or 0.62) * show)
            box(W / 2 - r + 2, cy - r + 2, 2 * r - 4, 2 * r - 4, r - 2, WHITE, (hot and 0.14 or 0.07) * show)
            icon(W / 2 + (paused and 3 * s or 0), cy, paused and "\238\157\168" or "\238\157\169", 36 * s, WHITE, show)
            hit(W / 2 - r, cy - r, 2 * r, 2 * r, { kind = "pause" })
        end
    end

    if show > 0 then
        box(px, py, pw, ph, 22 * s, WHITE, 0.16 * show)
        box(px + 1, py + 1, pw - 2, ph - 2, 21 * s, PANEL, 0.82 * show)
        -- avancée
        local bx, by, bw = px + 20 * s, py + 20 * s, pw - 40 * s
        local thick = (over(bx, by - 10 * s, bw, 20 * s) or (drag and drag.kind == "seek")) and 7 * s or 4 * s
        box(bx, by - thick / 2, bw, thick, thick / 2, WHITE, 0.22 * show)
        box(bx, by - thick / 2, math.max(thick, bw * frac), thick, thick / 2, ACCENT, show)
        box(bx + bw * frac - 7 * s, by - 7 * s, 14 * s, 14 * s, 7 * s, WHITE, show)
        hit(bx, by - 11 * s, bw, 22 * s, { kind = "seek", x = bx, w = bw })
        local cy = py + 56 * s
        local q = 18 * s
        local lx = px + 32 * s
        box(lx - q, cy - q, 2 * q, 2 * q, q, WHITE, (over(lx - q, cy - q, 2 * q, 2 * q) and 0.2 or 0) * show)
        icon(lx, cy, paused and "\238\157\168" or "\238\157\169", 16 * s, WHITE, show)
        hit(lx - q, cy - q, 2 * q, 2 * q, { kind = "pause" })
        text(px + 60 * s, cy, clock(pos) .. "  /  " .. clock(len), 13 * s, WHITE, 0.82 * show, 4)

        -- plein écran, puis le son
        local fx = px + pw - 32 * s
        box(fx - q, cy - q, 2 * q, 2 * q, q, WHITE, (over(fx - q, cy - q, 2 * q, 2 * q) and 0.2 or 0) * show)
        icon(fx, cy, mp.get_property_bool("fullscreen") and "\238\156\191" or "\238\157\128", 15 * s, WHITE, show)
        hit(fx - q, cy - q, 2 * q, 2 * q, { kind = "full" })
        local ex = fx
        if not audio then
            ex = fx - 40 * s
            local hot = over(ex - q, cy - q, 2 * q, 2 * q)
            box(ex - q, cy - q, 2 * q, 2 * q, q, masked and ACCENT or WHITE, (masked and 0.9 or hot and 0.2 or 0) * show)
            icon(ex, cy, "\238\180\154", 16 * s, masked and INK or WHITE, show) -- œil barré
            hit(ex - q, cy - q, 2 * q, 2 * q, { kind = "mask" })
        end
        local vw = (pw < 470 * s and 60 or 96) * s
        local vx = ex - q - vw - 16 * s
        local level = muted and 0 or math.min(1, volume / 100)
        box(vx, cy - 2 * s, vw, 4 * s, 2 * s, WHITE, 0.22 * show)
        box(vx, cy - 2 * s, math.max(4 * s, vw * level), 4 * s, 2 * s, WHITE, 0.95 * show)
        box(vx + vw * level - 6 * s, cy - 6 * s, 12 * s, 12 * s, 6 * s, WHITE, show)
        hit(vx - 8 * s, cy - 12 * s, vw + 16 * s, 24 * s, { kind = "volume", x = vx, w = vw })
        local mx = vx - 22 * s
        icon(mx, cy, level == 0 and "\238\157\143" or "\238\157\167", 16 * s, WHITE, show)
        hit(mx - q, cy - q, 2 * q, 2 * q, { kind = "mute" })
    end

    -- Au moment où tout disparaît : comment le faire revenir.
    if masked and show == 0 and hint then
        if hint == true then hint = mp.get_time() end
        local a = math.min(1, (hint + 2.5 - mp.get_time()) / 0.4)
        if a > 0 then
            box(W / 2 - 150 * s, H - 58 * s, 300 * s, 34 * s, 17 * s, PANEL, 0.82 * a)
            text(W / 2, H - 41 * s, "Interface cachée  \194\183  pause ou H pour la revoir", 13 * s, WHITE, 0.95 * a)
        else
            hint = nil
        end
    end

    ov.data = table.concat(ass, "\n")
    ov:update()
end

---------------------------------------------------------------- souris et clavier
local function slide(act)
    local f = math.max(0, math.min(1, (mouse.x - act.x) / act.w))
    if act.kind == "seek" then
        mp.commandv("seek", f * 100, "absolute-percent+exact")
    else
        mp.set_property_bool("mute", false)
        mp.set_property_number("volume", math.floor(f * 100 + 0.5))
    end
end

-- Lecture / pause ; à la fin du fichier, on reprend depuis le début.
local function toggle()
    if mp.get_property_bool("eof-reached") then
        mp.commandv("seek", 0, "absolute+exact")
        mp.set_property_bool("pause", false)
    else
        mp.command("cycle pause")
    end
end

local function mask()
    masked = not masked
    hint = masked or nil
    moved = mp.get_time()
    draw()
end

local function press(e)
    if e.event == "up" then drag = nil draw() return end
    if e.event ~= "down" then return end
    moved = mp.get_time()
    local m = mp.get_property_native("mouse-pos")
    if m then mouse = m end
    for i = #hits, 1, -1 do
        local h = hits[i]
        if over(h.x, h.y, h.w, h.h) then
            local a = h.act
            if a.kind == "pause" then toggle()
            elseif a.kind == "full" then mp.command("cycle fullscreen")
            elseif a.kind == "mask" then mask()
            elseif a.kind == "mute" then mp.command("cycle mute")
            elseif a.kind == "jump" then mp.commandv("seek", a.by, "relative")
            else drag = a slide(a) end
            draw()
            return
        end
    end
    -- ailleurs sur une vidéo : lecture / pause
    if not is_audio() then toggle() end
end

mp.add_forced_key_binding("MBTN_LEFT", "lecteur-clic", press, { complex = true })
mp.add_forced_key_binding("MBTN_LEFT_DBL", "lecteur-double", function() mp.command("cycle fullscreen") end)
mp.add_forced_key_binding("WHEEL_UP", "lecteur-plus", function() mp.command("add volume 5") moved = mp.get_time() end)
mp.add_forced_key_binding("WHEEL_DOWN", "lecteur-moins", function() mp.command("add volume -5") moved = mp.get_time() end)
mp.add_forced_key_binding("SPACE", "lecteur-espace", toggle)
mp.add_forced_key_binding("h", "lecteur-cacher", mask)
mp.add_forced_key_binding("H", "lecteur-cacher-maj", mask)
mp.add_forced_key_binding("ESC", "lecteur-echap", function()
    if mp.get_property_bool("fullscreen") then mp.set_property_bool("fullscreen", false) else mp.command("quit") end
end)

mp.observe_property("mouse-pos", "native", function(_, m)
    if not m then return end
    if m.x ~= mouse.x or m.y ~= mouse.y then moved = mp.get_time() end
    mouse = m
    if drag then slide(drag) end
    draw()
end)
for _, p in ipairs({ "pause", "volume", "mute", "fullscreen", "osd-dimensions", "duration", "media-title" }) do
    mp.observe_property(p, "native", draw)
end
mp.add_periodic_timer(0.05, draw)

---------------------------------------------------------------- forme d'onde
mp.register_event("file-loaded", function()
    peaks = nil
    moved = mp.get_time()
    if not is_audio() then return end
    local path = mp.get_property("path")
    mp.command_native_async({
        name = "subprocess", playback_only = false, capture_stdout = true, capture_size = 64 * 1024 * 1024,
        args = { FFMPEG, "-v", "quiet", "-i", path, "-vn", "-ac", "1", "-ar", "4000", "-f", "s16le", "-" },
    }, function(ok, res)
        local data = ok and res and res.stdout
        if not data or #data < BARS * 4 or path ~= mp.get_property("path") then return end
        local n = math.floor(#data / 2)
        local found, top = {}, 1
        for i = 1, BARS do
            local first, last = math.floor((i - 1) * n / BARS), math.floor(i * n / BARS) - 1
            local step = math.max(1, math.floor((last - first) / 600))
            local sum, count = 0, 0
            for k = first, last, step do
                local lo, hi = data:byte(k * 2 + 1, k * 2 + 2)
                if hi then
                    local v = lo + hi * 256
                    if v >= 32768 then v = 65536 - v end
                    sum, count = sum + v * v, count + 1
                end
            end
            found[i] = count > 0 and math.sqrt(sum / count) or 0
            top = math.max(top, found[i])
        end
        for i = 1, BARS do found[i] = found[i] / top end
        peaks = found
        draw()
    end)
end)
