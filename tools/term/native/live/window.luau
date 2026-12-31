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

local function request(op, args)
    local reply = host(encode({op=op, args=args},0,false))
    if reply.error then error(reply.error, 2) end
    return reply.value
end
local function pack(...)
    local result = table.pack(...)
    if result.n == 0 then error("missing result, explicitly return nil for null") end
    if result.n == 1 then return result[1] end
    for i=1,result.n do if result[i] == nil then result[i] = tern.json.null end end
    result.n = nil
    return tern.json.array(result)
end
local function ctl(...)
    local words = {}
    for i,v in {...} do words[i]=tostring(v) end
    return request("ctl",words)
end
function tern.json.decode(value) return request("decode",{text=value}) end
local jobs = setmetatable({}, {__mode="k"})
function await(value)
    local job = jobs[value]
    if not job then return value end
    if job.failure then error(job.failure,2) end
    if job.cancelled then return nil end
    if job.result == nil then job.result = request("join",{id=job.id}) end
    return job.result
end
function await_all(values)
    local results = tern.json.array()
    for k, value in values do results[k] = await(value) end
    return results
end
cx = {session={}, agents={}, screens={}, boards={}, browser={}, actions={}, files={}, processes={}, plugins={}}
function cx:ctl(...) return ctl(...) end
cx.documents, cx.databases, cx.hosts, cx.tabs, cx.panes, cx.tsp = {}, {}, {}, {}, {}, {}
function cx.documents:open(path) return ctl("look",path) end
function cx.documents:read(path) return cx.files:read(path) end
function cx.documents:write(path,text) return cx.files:write(path,text) end
function cx.databases:open(path) return ctl("look","db",path) end
-- Ordered effects execute on the window worker. Both plugin continuations
-- and await observe the same response, including nulls and errors.
local function operation(ctx,kind,method,args,originals)
    args.method=method
    local ok,result=pcall(request,kind,args)
    if ok and originals and type(result)=="number" then result=originals[result] end
    local ticket={}
    local job={}
    if ok and kind=="desktop" and result==tern.json.null then job.cancelled=true
    elseif ok then job.result=if result==nil then tern.json.null else result
    else job.failure=tostring(result) end
    jobs[ticket]=job
    function ticket:next(callback)
        return callback(job.result,job.failure,ctx())
    end
    return ticket
end
local function dataApis(ctx,check)
    local docs,db={},{}
    function docs:open(path,opts)
        check()
        return ctl("look",path)
    end
    for _,method in {"read","outline","search","write","edit","append","save"} do
        docs[method]=function(_,path,value)
            check()
            local args={path=path}
            if method=="read" or method=="edit" then args.opts=value else args.text=value end
            return operation(ctx,"doc",method,args)
        end
    end
    function db:open(path,opts)
        check()
        return operation(ctx,"db","open",{path=path,opts=opts})
    end
    for _,method in {"tables","schema","query","exec"} do
        db[method]=function(_,id,value,opts)
            check()
            local args={id=id,opts=opts}
            if method=="schema" then args.table=value else args.sql=value end
            return operation(ctx,"db",method,args)
        end
    end
    return docs,db
end
cx.docs,cx.db=dataApis(function() return cx end,function() end)
function cx.hosts:list() return request("hosts",{}) end
function cx.panes:list() return ctl("ls","--json") end
function cx.panes:move(id,direction) return ctl("move-pane",direction,id) end
function cx.panes:drop(id,target,side) return ctl("drop-pane",id,target,side) end
function cx.tabs:select(i) return ctl("select-tab",i) end
function cx.tabs:rename(i,title) return ctl("rename-tab",title,i) end
function cx.tabs:move(i,j) return ctl("move-tab",i,j) end
function cx.tsp:state(pane,id) return tern.json.decode(ctl("tsp",pane,"state",id)) end
function cx.tsp:change(pane,id,value)
    if type(value)=="table" then value=tern.json.encode(value) end
    return ctl("tsp",pane,"change",id,value)
end
for _,name in {"next","previous","focus","select","activate","send","edit","undo","redo"} do
    cx.tsp[name]=function(_,pane,id,...) return ctl("tsp",pane,name,id,...) end
end
for _,name in {"snapshot","act","goto","back","forward","reload","url","title","find","wait","key","mouse","tab","select","close-tab","ls"} do
    cx.browser[name]=function(_,...) return ctl("browser",name,...) end
end
function cx:ask_carly(text)
    assert(type(text)=="string" and string.find(text,"%S"),"expected a visible question")
    return ctl("to-agent",text)
end
function cx:inspect(opts)
    opts = opts or {}
    if opts.object == "settings" then return request("settings",{}) end
    if opts.object == "block" then return {pane=opts.id,text=ctl("text",opts.id),blocks=ctl("blocks",opts.id)} end
    return ctl("inspect","--json")
end
function cx:configure(patch)
    local result=request("configure",patch)
    cx.plugins:dispatch("settings_changed",patch)
    return result
end
function cx.session:list() return ctl("session","list") end
function cx.session:focused()
    for _,row in ctl("ls","--json") do
        if row.focused or row.active then return row.pane or row.id end
    end
    return request("focused",{})
end
function cx.session:panes() return ctl("ls","--json") end
function cx.session:pane(spec)
    if spec==nil then spec=self:focused() end
    for _,row in self:panes() do
        if tostring(spec)==tostring(row.pane) or tostring(spec)==row.window.."."..row.pane then return row end
    end
    return nil
end
function cx.session:resolve(spec)
    local row=self:pane(spec)
    return if row then row.pane else nil
end
function cx.session:tab_of(spec)
    local row=self:pane(spec)
    return if row then row.tab else nil
end
function cx.session:tabs()
    local out,seen=tern.json.array(),{}
    for _,row in self:panes() do
        local key=row.window.."."..row.tab
        if not seen[key] then
            seen[key]={id=row.tab,window=row.window,panes=tern.json.array()}
            table.insert(out,seen[key])
        end
        local tab=seen[key]
        table.insert(tab.panes,row.pane)
        if row.focused then tab.focused=row.pane end
    end
    return out
end
function cx.session:read(spec,opts)
    local pane=self:resolve(spec)
    if not pane then return nil end
    return ctl(if opts and opts.visible then "view" else "text",pane)
end
cx.layout={}
local function launchPane(args,launch)
    launch=launch or {}
    assert(not launch.block,"plugin block launches unavailable")
    if launch.cwd then
        assert(args[1]=="new-tab","split inherits cwd")
        table.insert(args,"--dir")
        table.insert(args,launch.cwd)
    end
    if launch.command then
        for _,arg in {"--","/bin/sh","-c",launch.command} do table.insert(args,arg) end
    end
    local id=ctl(table.unpack(args))
    return tonumber(id:match("(%d+)$"))
end
function cx.layout:new_tab(launch) return launchPane({"new-tab"},launch) end
function cx.layout:split(target,dir,launch)
    assert(dir=="left" or dir=="right" or dir=="up" or dir=="down","unknown split direction")
    local vertical=dir=="up" or dir=="down"
    local pane=launchPane({"split",if vertical then "down" else "right",target},launch)
    if dir=="left" or dir=="up" then ctl("drop-pane",pane,target,"swap") end
    return pane
end
function cx.layout:focus(pane) ctl("focus",pane) end
function cx.layout:close(pane) ctl("close-pane",pane) end
function cx.layout:move(pane,target,dir)
    local ok=pcall(ctl,"drop-pane",pane,target,dir)
    return ok
end
function cx:run(pane,text)
    assert(type(text)=="string","expected pane text")
    if text:sub(-1)=="\r" then return ctl("type",pane,text:sub(1,-2),"--enter") end
    return ctl("type",pane,text)
end
function cx:open(target,how)
    assert(type(target)=="string" and #target>0,"missing target")
    local flag=({tab="--tab",below="--down"})[how]
    assert(not how or flag or how=="beside" or how=="split" or how=="default","unsupported open mode")
    if target:match("^https?://") then return ctl("browser","open",target,flag) end
    return ctl("open",target,flag)
end
function cx:command(id) return ctl("do",id) end
function cx:window_key()
    local pane=self.session:pane()
    return if pane then tostring(pane.window) else ""
end
function cx.layout:name_tab(tab,name) ctl("rename-tab",name or "",tab) end
function cx.layout:order_tab(tab,position) ctl("move-tab",tab,position) end
function cx.layout:move_to_tab(pane,tab)
    local ok,message=pcall(ctl,"move",pane,"tab",tab)
    if not ok then return false,tostring(message) end
    return true
end
function cx.layout:move_to_new_tab(pane,session)
    assert(not session,"moving across sessions is unavailable")
    ctl("break-pane",pane)
    return cx.session:tab_of(pane)
end
local parked={}
function cx.layout:park(pane)
    local row=cx.session:pane(pane)
    if not row or not row.kept or row.kept=="" then return false,"no kept program" end
    local ok,reason=pcall(ctl,"park",pane)
    if not ok then return false,tostring(reason) end
    parked[pane]=row.kept
    return true
end
function cx.layout:unpark(pane)
    if not parked[pane] then return false,"pane not parked in this VM" end
    local ok,reason=pcall(ctl,"unpark",parked[pane])
    if not ok then return false,tostring(reason) end
    parked[pane]=nil
    return true
end
cx.settings={}
local function findSetting(key,all)
    local page,name=key:match("^([^.]+)%.([^.]+)$")
    name=name or key
    local item=all[name]
    assert(type(item)=="table" and item.type and
        (not page or page:lower()==item.page:lower() or page=="terminal" and name=="font_size"),"unknown setting: "..key)
    return name,item
end
function cx.settings:list(prefix)
    local values={}
    for name,entry in request("settings",{}) do
        if type(entry)=="table" and entry.type then
            local page=entry.page:lower()
            if not prefix or prefix=="" or page==prefix:lower() or name:sub(1,#prefix)==prefix then
                values[name]=entry.value
            end
        end
    end
    return values
end
function cx.settings:get(key)
    local all=request("settings",{})
    if not all[key] then
        local subtree={}
        for name,entry in all do
            if type(entry)=="table" and entry.page and entry.page:lower()==key:lower() then subtree[name]=entry.value end
        end
        if next(subtree) then return subtree end
    end
    local _,item=findSetting(key,all)
    return item.value
end
function cx.settings:set(key,value)
    local name=findSetting(key,request("settings",{}))
    return cx:configure({[name]=value}).current[name]
end
function cx.settings:set_many(patch) return cx:configure(patch).current end
function cx.settings:describe(key)
    local _,item=findSetting(key,request("settings",{}))
    local ok,value=pcall(tern.json.decode,item.default)
    return {type=item.type,default=if ok then value else item.default,page=item.page}
end
function cx.settings:themes()
    local out=tern.json.array()
    for line in ctl("theme","list"):gmatch("[^\r\n]+") do table.insert(out,(line:gsub(" %*$",""))) end
    return out
end
function cx.session:switch(name) return ctl("session","switch",name) end
function cx.session:new(name) return ctl("session","new",name) end
function cx.session:close(name) return ctl("session","close",name) end
function cx.session:rename(name) return ctl("session","rename",name) end
function cx.session:arrange(...) return ctl(...) end
function cx.agents:list()
    local list = tern.json.array()
    for _, row in ctl("ls","--json") do
        if row.state and row.state ~= "" then table.insert(list,row) end
    end
    return list
end
function cx.agents:start(...) return ctl("agent",...) end
function cx.agents:wait(id,seconds)
    local task = table.freeze({})
    jobs[task] = {id=request("watch",{id=id,seconds=seconds})}
    return task
end
function cx.screens:read(id) return ctl("text",id) end
function cx.screens:send(id,text,enter)
    if enter then return ctl("type",id,text,"--enter") end
    return ctl("type",id,text)
end
function cx.screens:run(id,command) return ctl("run",id,command) end
function cx.browser:open(url) return ctl("browser","open",url) end
function cx.browser:inspect(id) return ctl("browser","inspect",id) end
function cx:action(action) return self.actions:run(action) end
function cx.actions:run(action) return ctl("do",action) end
function cx.actions:list() return tern.json.decode(ctl("actions")) end
function cx.plugins:commands() return ctl("plugin","commands") end
function cx.boards:list() return tern.json.decode(ctl("canvases")) end
function cx.boards:open(path) return ctl("browser","canvas",path,"--tab") end
function cx:read_block(id) return self.screens:read(id) end
function cx:send_input(id,text,enter) return self.screens:send(id,text,enter) end
function cx:run_command(id,cmd) return self.screens:run(id,cmd) end
function cx:canvas_read(path) return request("canvas_read",{file=path}) end
function cx:canvas_edit(path,ops,open) return request("canvas_edit",{file=path,ops=ops,open=open}) end
function cx:canvas_history(path,action) return request("canvas_history",{file=path,action=action or "list"}) end
function cx:canvas_shot(path,area) return request("canvas_shot",{file=path,area=area}) end
cx.boards.read, cx.boards.edit = cx.canvas_read, cx.canvas_edit
cx.boards.history, cx.boards.shot = cx.canvas_history, cx.canvas_shot
function cx.files:read(path) return request("read",{path=path}) end
function cx.files:write(path,text) return request("write",{path=path,text=text}) end
function cx.files:list(path) return request("list",{path=path}) end
function cx.processes:run(argv,opts) return request("process",{argv=argv,opts=opts}) end
function cx.processes:start(argv,opts)
    local task = table.freeze({})
    jobs[task] = {id=request("start",{argv=argv,opts=opts})}
    return task
end
function cx.processes:list(pane) return ctl("process",pane) end
function cx.plugins:list() return request("plugins",{}) end
tern.fs = {
    read=function(path) return cx.files:read(path) end,
    write=function(path,s) return cx.files:write(path,s) end,
    list=function(path) return cx.files:list(path) end,
}
tern.process = {run=function(argv,opts,callback)
    if type(opts) == "function" then callback,opts = opts,nil end
    local r = cx.processes:run(argv,opts)
    if callback then callback(r) end
    return r
end}
function require(name)
    assert(name == "tern", "only the window API is available")
    return tern
end
-- Native split ids are valid only until the next structural edit.
function cx.session:layout(tab)
    local ok,value=pcall(ctl,"layout-tree",tab)
    if not ok then return nil end
    local doc=tern.json.decode(value)
    local function tree(i)
        local n=doc.nodes[i]
        if n.pane then return {pane=n.pane,kind="terminal"} end
        return {id=n.split,split=n.dir,ratio=n.ratio,tree(n.first),tree(n.second)}
    end
    local zoomed
    for _,p in self:panes() do if p.tab==tab and p.zoomed then zoomed=p.pane end end
    return {tab=doc.tab,root=tree(doc.root),focus=doc.focused,color=doc.color,zoomed=zoomed,floats=tern.json.array()}
end
function cx.session:sessions()
    local result=tern.json.array()
    for line in ctl("session","list"):gmatch("[^\r\n]+") do
        local name,count,id=line:match("^(.-)%s+(%d+) tabs, window (%d+)")
        if name then
            local active=name:match(" %*$")~=nil
            table.insert(result,{id=tonumber(id),name=(name:gsub(" %*$","")),tabs=tonumber(count),active=active})
        else
            local saved=line:match("^(.-)%s+%d+ tabs, not shown")
            if saved then table.insert(result,{id=-#result-1,name=saved,active=false}) end
        end
    end
    return result
end
function cx.session:find_session(spec)
    for _,s in self:sessions() do
        if s.name==spec or tostring(s.id)==tostring(spec) then return s.id end
    end
    return nil
end
function cx.session:find_tab(spec,session)
    for _,row in self:panes() do
        if (not session or session==row.window or session==row.session) and
           (tostring(spec)==tostring(row.tab) or spec==row.tab_name) then return row.tab end
    end
    return nil
end
function cx.session:clear_alert(spec)
    local id=self:resolve(spec)
    if not id then return false end
    ctl("clear-alert",id)
    return true
end
function cx.session:selection(pane,opts)
    local cap=math.clamp((opts or {}).max_chars or 8000,0,64000)
    local function selection(id)
        if id==nil then return nil end
        local raw=ctl("selection-text",id)
        if raw=="" then return nil end
        local text=tern.json.decode(raw)
        local cutoff=utf8.offset(text,cap+1)
        return {pane=id,kind="terminal",text=if cutoff then text:sub(1,cutoff-1) else text,
            chars_clipped=if cutoff and cutoff<=#text then true else nil}
    end
    if pane~=nil then return selection(self:resolve(pane)) end
    local sel=selection(self:focused())
    if sel then return sel end
    for _,p in self:panes() do
        local found=selection(p.pane)
        if found then return found end
    end
    return nil
end
function cx.layout:resize(pane,dir,cells)
    local ok=pcall(ctl,"layout-resize",pane,dir,cells)
    return ok
end
function cx.layout:set_ratio(tab,split,ratio)
    local ok=pcall(ctl,"layout-ratio",tab,split,ratio)
    return ok
end
function cx.layout:even(tab) ctl("layout-even",tab) end
function cx.layout:color_tab(tab,color)
    local label=if not color or color=="" then "None" else color:sub(1,1):upper()..color:sub(2):lower()
    ctl("layout-color",tab,label)
end
local function accepted(...)
    local ok,msg=pcall(ctl,...)
    if not ok then return false,tostring(msg) end
    return true
end
local floatingPane
function cx.layout:float(pane,over,corner,opts)
    if not cx.session:pane(pane) or over and not cx.session:pane(over) then return false,"unknown pane" end
    if corner and not table.find({"tl","tr","bl","br"},corner) then return false,"unknown corner" end
    local ok,err=accepted("pip",pane)
    if ok then
        floatingPane=pane
        if corner then
            local labels={tl="top left",tr="top right",br="bottom right",bl="bottom left"}
            for i=1,4 do
                if ctl("pip-corner"):find(labels[corner],1,true) then break end
            end
        end
    end
    if ok and (over or opts and opts.size) then return true,"native floating window uses its default placement" end
    return ok,err
end
function cx.layout:dock(pane,target,dir)
    if floatingPane~=pane then return false,"pane is not floating" end
    local ok,err=accepted("dock")
    if ok then floatingPane=nil end
    if ok and target and dir then return accepted("drop-pane",pane,target,dir) end
    return ok,err
end
function cx.layout:rename_session(session,name)
    for _,s in cx.session:sessions() do
        if s.id==session or s.name==session then
            if s.active then return accepted("session","rename",name) end
            return accepted("rename",s.name,name)
        end
    end
    return false,"unknown session"
end
function cx.layout:snapshot()
    return {id=tonumber(ctl("layout-capture")),window=cx:window_key(),focus=cx.session:focused(),tabs=cx.session:tabs()}
end
function cx.layout:restore(snap)
    if not snap or not snap.id or snap.window~=cx:window_key() then return false,"wrong window" end
    return accepted("layout-recall",snap.id)
end
function cx.layout:tab(spec)
    local function first(node,cwd)
        while node[1] do
            assert(node[2] and not node[3],"expected two branches")
            cwd=node.cwd or cwd
            node=node[1]
        end
        local launch=table.clone(node.launch or {})
        launch.cwd=launch.cwd or node.cwd or cwd
        return launch
    end
    local function build(node,pane)
        local anchor=pane or self:new_tab(first(node))
        if node[1] then
            local other=self:split(anchor,node.split or "right",first(node[2]))
            local tab=cx.session:tab_of(anchor)
            if node.ratio then
                local function parent(tree)
                    if not tree.id then return nil end
                    if tree[1].pane==other or tree[2].pane==other then return tree.id end
                    return parent(tree[1]) or parent(tree[2])
                end
                local id=parent(cx.session:layout(tab).root)
                assert(id and self:set_ratio(tab,id,node.ratio),"invalid ratio")
            end
            build(node[1],anchor)
            build(node[2],other)
        end
        return anchor
    end
    local ok,pane=pcall(build,spec)
    if not ok then return nil,tostring(pane) end
    local tab=cx.session:tab_of(pane)
    if spec.name then self:name_tab(tab,spec.name) end
    return tab
end
function cx.layout:arrange(spec)
    local snap=self:snapshot()
    local function apply()
        assert(type(spec.tabs)=="table" and #spec.tabs>0,"missing tabs")
        local session=cx.session:pane().session
        assert(not spec.session or spec.session==session or spec.session==cx.session:find_session(session),"wrong session")
        local used,plans={},{}
        local function add(group)
            local ids={}
            for _,id in group.blocks or {} do
                local pane=cx.session:pane(id)
                assert(pane and pane.session==session and not used[pane.pane],"unknown or duplicate block")
                used[pane.pane]=true
                table.insert(ids,pane.pane)
            end
            local tab=group.tab and assert(cx.session:find_tab(group.tab,session),"unknown tab")
            local anchor=tab and cx.session:layout(tab).focus or ids[1]
            assert(anchor,"empty group")
            table.insert(plans,{anchor=anchor,ids=ids,spec=group,existing=tab})
        end
        for _,group in spec.tabs do add(group) end
        if spec.rest=="last" then
            local rest={}
            for _,pane in cx.session:panes() do
                if pane.session==session and not used[pane.pane] then table.insert(rest,pane.pane) end
            end
            if #rest>0 then add({blocks=rest,name="Other"}) end
        end
        for _,p in plans do
            if not p.existing and #p.ids>0 then
                local tab=cx.session:tab_of(p.anchor)
                if cx.session:layout(tab).root.id then assert(self:move_to_new_tab(p.anchor)) end
            end
            local prev=p.anchor
            for i,id in p.ids do
                if id~=p.anchor then
                    local dir=if p.spec.split=="rows" or p.spec.split=="grid" and i%2==1 then "down" else "right"
                    assert(self:move(id,prev,dir),"move failed")
                    prev=id
                end
            end
            local tab=cx.session:tab_of(p.anchor)
            if p.spec.name then self:name_tab(tab,p.spec.name) end
            if p.spec.color then self:color_tab(tab,p.spec.color) end
            if p.spec.split then self:even(tab) end
        end
        self:focus(snap.focus)
        local rows=tern.json.array()
        for _,tab in cx.session:tabs() do
            if cx.session:pane(tab.panes[1]).session==session then
                table.insert(rows,{id=tab.id,position=tab.id,name=cx.session:pane(tab.panes[1]).tab_name,blocks=tab.panes})
            end
        end
        return rows
    end
    local ok,value=pcall(apply)
    if ok then return value end
    local restored,reason=self:restore(snap)
    return nil,tostring(value)..(if restored then "" else " / "..tostring(reason))
end
function cx.settings:keybinds()
    local overrides=tern.json.decode(ctl("key-overrides"))
    for k,v in overrides do if v=="unbind" then overrides[k]=tern.json.array() end end
    return overrides
end
function cx.settings:bind(chord,action)
    if type(action)=="table" then
        for _,candidate in action do if pcall(ctl,"bind",chord,candidate) then return true end end
        error("no available action")
    end
    ctl("bind",chord,action)
    return true
end
function cx.settings:unbind(chord) ctl("unbind",chord); return true end
function cx.settings:reset(chord) ctl("reset-binding",chord); return true end
local notes={}
local function scopedWindow(fresh,owner,check,context)
    local function run(op,data)
        check()
        data.owner=owner
        data.method=op
        return request("panel",data)
    end
    local panel={}
    function panel:open(spec)
        local pane=run("open",{kind="canvas",spec=spec})
        if spec.ratio and spec.how~="tab" then
            local tab=cx.session:tab_of(pane)
            local function place(t)
                if not t.id then return end
                if t[1].pane==pane or t[2].pane==pane then
                    cx.layout:set_ratio(tab,t.id,if t[1].pane==pane then spec.ratio else 1-spec.ratio)
                else place(t[1]); place(t[2]) end
            end
            place(cx.session:layout(tab).root)
        end
        return pane
    end
    function panel:set(pane,change) return run("set",{pane=pane,change=change}) end
    function panel:get(pane)
        local value=run("get",{pane=pane})
        if value==tern.json.null then return nil end
        return value
    end
    function panel:list() return run("list",{}) end
    function panel:reveal(pane,target) return run("reveal",{pane=pane,target=target}) end
    fresh.canvas=panel
    local wb={}
    function wb:open(opts)
        check()
        return operation(context,"panel","open",{kind="whiteboard",owner=owner,spec=opts or {}})
    end
    local function boardId(pane)
        if pane then return assert(cx.session:resolve(pane),"unknown pane") end
        return nil
    end
    function wb:read(pane,query) return run("read",{pane=boardId(pane),query=query}) end
    function wb:edit(pane,edits) return run("edit",{pane=boardId(pane),edits=edits}) end
    fresh.whiteboard=wb
    if fresh.docs then
        function fresh.docs:new_note(title,markdown)
            return run("open",{kind="note",spec={title=title,markdown=markdown,how="tab"}})
        end
    end
    for _,op in {"pick","prompt"} do
        fresh[op]=function(_,opts)
            check()
            opts=opts or {}
            local items=nil
            if op=="pick" then
                items=opts.items
                assert(type(items)=="table" and #items>0,"cx:pick: expected at least one item")
                opts=table.clone(opts)
                opts.items=tern.json.array()
                for index,item in items do
                    assert(type(item)=="table" and type(item.label)=="string","cx:pick: invalid item "..tostring(index))
                    -- Preserve the original object, even when it carries a callback.
                    table.insert(opts.items,{label=item.label,group=item.group,detail=item.detail,current=item.current})
                end
            end
            return operation(context,"desktop",op,{opts=opts,owner=owner},items)
        end
    end
    function fresh:copy(text)
        check()
        assert(type(text)=="string","expected clipboard text")
        return request("desktop",{method="copy",text=text})
    end
    function fresh:toast(level,text,sub)
        check()
        assert(table.find({"success","info","warning","error"},level),"unsupported level")
        ctl("window-toast",text..(if sub then "\n"..sub else ""))
    end
    function fresh:notify(opts)
        check()
        assert(type(opts.title)=="string" and opts.title~="","expected notification title")
        if owner=="carly" then return false end
        return request("desktop",{method="notify",owner=owner,opts=opts})
    end
    function fresh:remove_notification(id)
        check()
        if owner=="carly" then return false end
        return request("desktop",{method="remove",owner=owner,opts={id=id or ""}})
    end
    local function paneNotes(pane)
        check()
        local row=cx.session:pane(pane)
        if not row then return nil end
        local key=tostring(row.window).."/"..tostring(row.pane).."/"..row.kept
        notes[key]=notes[key] or {}
        return notes[key]
    end
    function fresh.session:annotate(pane,note)
        local store=paneNotes(pane)
        if not store then return false end
        local allowed={id=true,ranges=true,surface=true,look=true,tone=true,muted=true,badge=true,title=true}
        for k in note do assert(allowed[k],"unknown note property "..k) end
        assert(type(note.id)=="string" and #note.id>=1 and #note.id<=64,"invalid id")
        assert(#note.ranges>=1 and #note.ranges<=16,"invalid ranges")
        for _,r in note.ranges do
            assert(type(r.node)=="string" and #r.node>0 and r.from>=0 and r.from%1==0 and r.to>=r.from and r.to%1==0,"invalid range")
            assert(not r.of or r.of=="source" or r.of=="drawn","invalid offset type")
        end
        assert(not note.look or note.look=="highlight" or note.look=="underline","invalid annotation look")
        assert(not note.tone or table.find({"accent","info","success","warning","error","pending","neutral","muted","user"},note.tone),"invalid tone")
        assert(not note.badge or #note.badge>=1 and #note.badge<=32,"invalid badge")
        assert(not note.title or #note.title<=200,"invalid title")
        local item=tern.json.decode(tern.json.encode(note))
        item.owner=owner
        store[owner.."/"..note.id]=item
        return true
    end
    function fresh.session:unannotate(pane,id)
        local store=paneNotes(pane)
        if not store then return false end
        local changed=false
        for key,note in store do
            if note.owner==owner and (not id or id==note.id) then store[key]=nil; changed=true end
        end
        return changed
    end
    function fresh.session:annotations(pane)
        local result=tern.json.array()
        for _,item in paneNotes(pane) or {} do table.insert(result,item) end
        table.sort(result,function(a,b) return a.id<b.id end)
        return tern.json.decode(tern.json.encode(result))
    end
end
scopedWindow(cx,"carly",function() end,function() return cx end)
function cx.session:surface(spec,opts)
    local pane=self:resolve(spec)
    if not pane then return nil end
    local panel=cx.canvas:get(pane)
    if panel then return {sf="canvas",pane=pane,root=panel.view or {k="md",p={text=panel.md}}} end
    local doc=tern.json.decode(ctl("surface-tree",pane))
    if not doc or doc==tern.json.null then return nil end
    local stack={}
    local root={k="col",c=tern.json.array()}
    for _,node in doc.nodes do
        local parent=stack[node.depth] or root
        parent.c=parent.c or tern.json.array()
        table.insert(parent.c,node)
        stack[node.depth+1]=node
    end
    doc.root=root
    doc.pane=pane
    return doc
end
function cx.session:view(spec,opts)
    local doc=self:surface(spec,opts)
    if doc then
        doc.root.annotations=self:annotations(spec)
        return doc.root
    end
    local pane=self:resolve(spec)
    if not pane then return nil end
    return {k="text",p={text=ctl("view",pane)},annotations=self:annotations(pane)}
end
function cx.session:event(spec,ev)
    local pane=assert(self:resolve(spec),"unknown pane")
    local panel=cx.canvas:get(pane)
    if panel then
        assert(ev.ev=="action","unsupported panel event")
        return cx.plugins:dispatch("canvas_action",{pane=pane,node=ev.id,act=ev.act,owner=panel.owner,value=ev.value})
    end
    local op=ev.ev
    if op=="action" then return ctl("tsp",pane,"action",ev.id,ev.act) end
    if op=="change" then return cx.tsp:change(pane,ev.id,ev.value) end
    if op=="select" then return ctl("tsp",pane,"select-item",ev.id,ev.item) end
    if op=="focus" or op=="send" or op=="undo" or op=="redo" then return ctl("tsp",pane,op,ev.id) end
    error("unsupported surface event")
end
local function scheduling(by)
    local api = {}
    function api.schedule(spec) return request("schedule",{action="schedule",by=by,spec=spec}) end
    function api.tasks(scope)
        if scope=="all" then
            assert(by=="carly","only the user may inspect other sessions")
            return request("all_tasks",{})
        end
        return request("schedule",{action="tasks",by=by})
    end
    function api.pending() return request("schedule",{action="pending",by=by}) end
    function api.ack(id,at) return request("schedule",{action="ack",id=id,at=at,by=by}) end
    function api.heartbeat(seconds) return request("schedule",{action="heartbeat",seconds=seconds,by=by}) end
    for _, op in {"cancel","pause","resume"} do
        api[op] = function(id) return request("schedule",{action=op,by=by,id=id}) end
    end
    return api
end
tern.carly = scheduling("carly")
cx.carly = tern.carly
local describe
function help(topic)
    if topic then return describe(topic) end
    return {
        window="cx:inspect(), cx:inspect({object='settings'}), cx:configure(patch), cx:ctl(...), cx.session:focused()",
        blocks="cx:read_block(id), cx:send_input(id,text,enter), cx:run_command(id,cmd), cx.agents:list(), cx.agents:start(), cx.agents:wait(id,seconds)",
        boards="cx.boards:list(), cx.boards:open(file), cx:canvas_read(file), cx:canvas_edit(file,ops,open), cx:canvas_history(file,action), cx:canvas_shot(file,area)",
        actions="cx.actions:list(), cx.actions:run(action), cx.plugins:commands()",
        files="await(cx.processes:start(argv,opts)), cx.files:read(path), cx.files:write(path,text), cx.files:list(path), cx.processes:run(argv,opts)",
        schedule="tern.carly.schedule({title=...,when='in 20m',prompt=...}), tasks(), pause(id), resume(id), cancel(id). pending(), ack(id,at), heartbeat(seconds), tasks('all'). Prompts queue unless delivery='local' explicitly requests a private text-only turn.",
        terminal="cx.tsp:state(pane,id), cx.tsp:change(pane,id,value), cx.tabs:move(from,to), cx.panes:drop(id,onto,side), cx.browser:snapshot(id)",
        resources="cx.documents:open(path), cx.databases:open(path), cx.hosts:list(), cx:ask_carly(text) stages a draft",
        docs="await(cx.docs:read(path, {from=1,lines=50})), outline, search, write, edit, append, save. Closed UTF-8 files only.",
        db="local db=await(cx.db:open(path)); return await(cx.db:tables(db)). schema, query, exec. Read-only by default.",
        plugins="help('plugins.NAME'), cx.plugins:list(), await(plugins[name].export(...)), await_all(values)",
    }
end

-- Load exports only on explicit reference. Plugin-local globals never
-- replace the window VM's globals. Reload a changed plugin on the next call.
local loaded = {}
local function exports(name)
    local entry = request("plugin",{name=name})
    if loaded[name] and loaded[name].fs == entry.fs and loaded[name].process == entry.process and loaded[name].source == entry.source then return loaded[name].api end
    local api, docs, callbacks = {}, {}, nil
    local provider
    local commands, handlers, bindings, blocks = {}, {}, {}, {}
    local scheduler = scheduling("plugin:"..name)
    local function current()
        local latest = request("plugin",{name=name})
        assert(entry.source == latest.source and entry.fs == latest.fs and entry.process == latest.process, "plugin changed or grant revoked")
    end
    local function guarded(api)
        local wrapped = {}
        for k,fn in api do
            if type(fn)=="function" then
                wrapped[k]=function(...) current(); return fn(...) end
            else
                wrapped[k]=fn
            end
        end
        return wrapped
    end
    scheduler=guarded(scheduler)
    local function context()
        local fresh = guarded(cx)
        for k,api in cx do
            if type(api)=="table" then fresh[k]=guarded(api) end
        end
        if not entry.process then
            for _,op in {"new_tab","split"} do
                local method=fresh.layout[op]
                fresh.layout[op]=function(self,...)
                    local args=table.pack(...)
                    local launch=args[if op=="split" then 3 else 1]
                    assert(not launch or not launch.command,"process grant required")
                    return method(self,...)
                end
            end
        end
        fresh.carly = scheduler
        if entry.fs then
            fresh.docs,fresh.db=dataApis(context,current)
        else
            fresh.files=nil; fresh.documents=nil; fresh.databases=nil; fresh.docs=nil; fresh.db=nil
        end
        if not entry.process then fresh.processes=nil end
        scopedWindow(fresh,name,current,context)
        return fresh
    end
    local messages = tern.json.array()
    local function log(message)
        if #messages == 32 then table.remove(messages,1) end
        table.insert(messages,string.sub(tostring(message),1,512))
    end
    local plugin = {json=tern.json, carly=scheduler, log={info=log,warn=log,error=log}}
    function plugin.on(event,callback)
        assert(type(event)=="string" and type(callback)=="function","expected an event handler")
        handlers[event]=handlers[event] or {}
        table.insert(handlers[event], callback)
        return function()
            local i=table.find(handlers[event],callback)
            if i then table.remove(handlers[event],i) end
        end
    end
    function plugin.bind(chord,action)
        assert(type(chord)=="string" and #chord>0 and (type(action)=="function" or type(action)=="string"),"bad key binding")
        bindings[chord]=action
    end
    function plugin.block(spec)
        assert(type(spec.id)=="string" and spec.id:match("^[%w_%-]+$") and type(spec.render)=="function","invalid block")
        assert(not blocks[spec.id],"duplicate block")
        blocks[spec.id]=spec
    end
    function plugin.command(spec)
        assert(type(spec.id)=="string" and spec.id:match("^[%w_%-]+$") and type(spec.run)=="function","invalid command")
        assert(spec.id~="bind" and not commands[spec.id],"reserved or duplicate command")
        local function enabled()
            current()
            if not spec.available then return true end
            local ok,result=pcall(spec.available,context())
            return ok and result
        end
        for _,key in spec.keys or {} do plugin.bind(key,"plugin."..name.."."..spec.id) end
        commands[spec.id]={title=spec.title or spec.id,enabled=enabled,run=function() assert(enabled(),"command unavailable"); return spec.run(context()) end}
    end
    if entry.fs then plugin.fs=guarded(tern.fs) end
    function plugin.carly.context(fn)
        assert(type(fn)=="function","expected a context provider")
        provider=fn
    end
    if entry.process then
        plugin.process = {run=function(argv,opts,callback)
            current()
            if type(opts) == "function" then callback,opts = opts,nil end
            if not callback then return cx.processes:run(argv,opts) end
            assert(callbacks,"process callback outside an export")
            local job=cx.processes:start(argv,opts)
            table.insert(callbacks,function()
                callback(await(job),context())
            end)
            return job
        end}
    end
    function plugin.carly.export(key, spec, fn)
        if type(spec) == "function" then fn = spec end
        assert(type(key)=="string" and type(fn)=="function", "invalid export")
        docs[key]=if type(spec)=="table" then {sig=spec.sig,doc=spec.doc} else {}
        api[key]=function(...)
            current()
            local n, varargs = debug.info(fn,"a")
            local a = table.pack(...)
            local count = if varargs then a.n else math.max(n-2,0)
            assert(a.n <= count, "too many arguments for " .. key)
            local answer,failed,waiting,deadline
            local call = {cancelled=false}
            function call:reply(...)
                if self.cancelled then return false end
                answer,self.cancelled=pack(...),true
                return true
            end
            call.answer=call.reply
            function call:fail(reason)
                if self.cancelled then return false end
                failed,self.cancelled=tostring(reason),true
                return true
            end
            function call:wait(ms)
                waiting=true
                deadline=request("clock",{})+(ms or 12000)
                if ms and ms<=0 then call:fail("plugin timed out") end
            end
            a[count+1],a[count+2]=context(),call
            callbacks={}
            local out=table.pack(pcall(fn,table.unpack(a,1,count+2)))
            local pending=callbacks
            callbacks=nil
            if not out[1] then error(out[2]) end
            for _,callback in pending do
                if not call.cancelled then callback() end
            end
            if deadline and request("clock",{}) > deadline then error("plugin timed out") end
            if failed then error(failed) end
            if call.cancelled then return answer end
            assert(not waiting,"plugin did not reply")
            call.cancelled=true
            return pack(table.unpack(out,2,out.n))
        end
    end
    local env={require=function(k) assert(k=="tern"); return plugin end, assert=assert, error=error,
        ipairs=ipairs, pairs=pairs, tostring=tostring, tonumber=tonumber, type=type, math=math, string=string,
        table=table, utf8=utf8, select=select, pcall=pcall, unpack=unpack, await=await, await_all=await_all}
    local f = compile(entry.source)
    setfenv(f,env)
    f()
    loaded[name]={source=entry.source,api=api,fs=entry.fs,process=entry.process,
        docs=docs,provider=provider,context=context,commands=commands,blocks=blocks,bindings=bindings,messages=messages,handlers=handlers,current=current}
    return api
end
function cx.session:block_types()
    local result=tern.json.array({{kind="canvas",title="Canvas",icon="file",palette=true,fullscreen=false},
        {kind="whiteboard",title="Whiteboard",icon="pencil",palette=true,fullscreen=false}})
    for _,name in cx.plugins:list() do
        if pcall(exports,name) then
            for id,spec in loaded[name].blocks do
                table.insert(result,{kind=name.."."..id,title=spec.title or id,icon=spec.icon or "puzzle",palette=spec.palette~=false,fullscreen=spec.fullscreen==true})
            end
        end
    end
    return result
end
function cx:new_block(kind,args,how,opts)
    local spec=table.clone(opts or {})
    spec.how=how
    if kind=="whiteboard" then return await(self.whiteboard:open(spec)) end
    if kind=="canvas" then
        spec.title=(args or {})[1] or "Canvas"
        spec.md=(args or {})[2] or ""
        return self.canvas:open(spec)
    end
    local name,id=kind:match("^([%w_%-]+)%.([%w_%-]+)$")
    if not name or not pcall(exports,name) then return nil end
    local entry=loaded[name]
    local block=entry.blocks[id]
    if not block then return nil end
    local view=block.render(args or {},entry.context())
    spec.title=block.title or id
    if type(view)=="string" then spec.md=view else spec.view=view end
    return entry.context().canvas:open(spec)
end
describe=function(topic)
    local name = string.match(topic,"^plugins%.(.+)$")
    assert(name,"use help() or help('plugins.NAME')")
    exports(name)
    local plugin=loaded[name]
    local result={exports=plugin.docs,commands={},messages=plugin.messages}
    for id,cmd in plugin.commands do if cmd.enabled() then result.commands[id]=cmd.title end end
    if plugin.provider then
        local ok,value=pcall(plugin.provider,plugin.context())
        if ok and type(value)=="string" then result.context=string.sub(value,1,400) end
    end
    return result
end
function cx.plugins:key(name,chord)
    exports(name)
    local entry=loaded[name]
    local action=entry.bindings[chord]
    assert(action,"unknown binding")
    if type(action)=="function" then return action(entry.context()) end
    return cx:action(action)
end
function cx.plugins:dispatch(event,payload)
    local count=0
    for name,registration in loaded do
        if registration.handlers[event] and pcall(registration.current) then
            for _,callback in table.clone(registration.handlers[event]) do
                callback(payload,registration.context())
                count+=1
            end
        end
    end
    return count
end
function cx.plugins:context()
    local result=tern.json.array()
    local available=1600
    for _,name in cx.plugins:list() do
        local ok,info=pcall(describe,"plugins."..name)
        if ok and info.context and available>0 then
            local value=string.sub(info.context,1,available)
            table.insert(result,{name=name,context=value,exports=info.exports})
            available-=#value
        end
    end
    return result
end
function cx.plugins:reload(name)
    loaded[name]=nil
    exports(name)
    return describe("plugins."..name)
end
local builtInAction = cx.actions.run
function cx.actions:run(action)
    if action == "carly_tasks" then return tern.carly.tasks() end
    local name,id = action:match("^plugin%.([%w_%-]+)%.([%w_%-]+)$")
    if name then
        exports(name)
        local command = loaded[name].commands[id]
        if command then
            local response=command.run()
            cx.plugins:dispatch("command_finished",{id=action,plugin=name})
            return response
        end
    end
    return builtInAction(self,action)
end
plugins=setmetatable({}, {__index=function(_, name) return exports(name) end})
return function(source)
    local result = pack(compile(source)())
    local text = encode(result,0,false)
    assert(#text <= 1048576,"result exceeds 1 MiB")
    return text
end
