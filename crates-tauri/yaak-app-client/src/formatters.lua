-- Demo-Formatter für den viewer-demo Response-Viewer.
-- Hinweis: Lua-Patterns kennen keine Alternation ('|'), daher werden
-- disjunkte Feld-Suffixe ('_at$' oder 'date$' oder 'time$' usw.) in detect
-- via field:find geprüft – je Konzept genau ein Formatter, Reihenfolge zählt.

pharago.register_formatter{
  name = 'unix-epoch',
  detect = function(value, field)
    -- Groessen-Felder (10-stellige Byte-Zahlen) sind keine Epochen.
    return not (field:find('_bytes$') or field:find('size$'))
      and pharago.util.is_epoch(value)
  end,
  render = function(value)
    return pharago.util.epoch_to_iso(value)
  end,
}

pharago.register_formatter{
  name = 'iso-timestamp-pretty',
  detect = function(value, field)
    if type(value) ~= 'string' then return false end
    if not (field:find('_at$') or field:find('date$') or field:find('time$')) then
      return false
    end
    return value:find('T', 1, true) ~= nil and value:find(':', 1, true) ~= nil
  end,
  render = function(value)
    local y, mo, d, h, mi, s =
      value:match('^(%d%d%d%d)%-(%d%d)%-(%d%d)T(%d%d):(%d%d):(%d%d)')
    if not y then return nil end
    return string.format('%02d.%02d.%04d %02d:%02d:%02d UTC',
      tonumber(d), tonumber(mo), tonumber(y), tonumber(h), tonumber(mi), tonumber(s))
  end,
}

pharago.register_formatter{
  name = 'duration-pretty',
  detect = function(value, field)
    if type(value) ~= 'number' or value < 0 then return false end
    return field:find('_ms$') ~= nil or field:find('_duration$') ~= nil
  end,
  render = function(value)
    if value < 1000 then return string.format('%g ms', value) end
    return string.format('%.2f s', value / 1000)
  end,
}

pharago.register_formatter{
  name = 'bytes-human',
  detect = function(value, field)
    if type(value) ~= 'number' or value < 0 then return false end
    return field:find('size$') ~= nil or field:find('_bytes$') ~= nil
  end,
  render = function(value)
    local units = { 'B', 'KB', 'MB', 'GB' }
    local v, i = value, 1
    while v >= 1024 and i < #units do
      v = v / 1024
      i = i + 1
    end
    if i == 1 then return string.format('%g B', v) end
    return string.format('%.1f %s', v, units[i])
  end,
}
