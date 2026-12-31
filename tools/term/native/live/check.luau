-- The host supplies data, never code, to the window VM. Each session keeps
-- one VM so functions, lexical closures, tables and references survive calls.
local host, compile = __host, __compile
__host, __compile = nil, nil
tern = {}
local function jsonString(text)
  return '"' .. string.gsub(text, '[%z\1-\31\\"]', function(c)
    return string.format("\\u%04x", string.byte(c))
  end) .. '"'
end
local arrays = setmetatable({}, { __mode = "k" })
tern.json = { null = table.freeze({}) }
function tern.json.array(t)
  t = t or {}
  arrays[t] = true
  return t
end
local function encode(x, depth, pretty)
  if depth > 128 then error("value is nested too deeply") end
  if x == nil or x == tern.json.null then return "null" end
  if type(x) == "string" then return jsonString(x) end
  if type(x) == "number" and (x ~= x or math.abs(x) == math.huge) then error("non-finite number") end
  if type(x) == "boolean" or type(x) == "number" then return tostring(x) end
  if type(x) ~= "table" then error("expected a JSON value") end
  local count, indexed = 0, true
  for key in x do
    count += 1
    if type(key) ~= "number" or key < 1 or key % 1 ~= 0 then indexed = false end
  end
  local list = indexed and count == #x and (count > 0 or arrays[x])
  local open, close = if list then "[" else "{", if list then "]" else "}"
  if count == 0 then return open .. close end
  local items = {}
  if list then
    for i = 1, #x do table.insert(items, encode(x[i], depth + 1, pretty)) end
  else
    for key, value in x do
      if type(key) ~= "string" and type(key) ~= "number" then error("expected string or numeric key") end
      table.insert(items, jsonString(tostring(key)) .. (if pretty then ": " else ":") .. encode(value, depth + 1, pretty))
    end
    table.sort(items)
  end
  if not pretty then return open .. table.concat(items, ",") .. close end
  local indent = "\n" .. string.rep("  ", depth)
  return open .. indent .. "  " .. table.concat(items, "," .. indent .. "  ") .. indent .. close
end
function tern.json.encode(value, pretty) return encode(value, 0, pretty) end

-- No terminal, files, processes, plugin exports, compiler or host effects.
return function(input)
    local factory = compile(input.source)
    setfenv(factory, {math=math, string=string, table=table, utf8=utf8, assert=assert,
        error=error, ipairs=ipairs, pairs=pairs, tostring=tostring, tonumber=tonumber,
        type=type, select=select, pcall=pcall})
    local check = factory()
    assert(type(check) == "function", "check must return a function")
    local started = os.clock()
    local result = check(input.event, {}, input.state)
    assert(os.clock()-started <= .05,"check exceeded 50 ms")
    assert(result == nil or result == false or type(result) == "string" or type(result) == "table", "invalid result")
    local text = encode({result=result, state=input.state}, 0, false)
    assert(#text <= 32768, "check response exceeds 32 KiB")
    return text
end
