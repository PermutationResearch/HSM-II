#!/bin/bash
set -eu
here=$(cd "$(dirname "$0")" && pwd)
src=$1
obj=$2
dest=$3
mkdir -p "$dest"
clang++ -std=c++17 -Os -I"$src/VM/include" -I"$src/Compiler/include" -I"$src/Ast/include" -I"$src/Common/include" -I"$src/Bytecode/include" \
  "$here/vm.cpp" -L"$obj" -lLuau.Compiler -lLuau.Ast -lLuau.Bytecode -lLuau.VM -lLuau.Common -o "$dest/blood-lua"
clang++ -std=c++17 -Os -fobjc-arc -framework AppKit "$here/render.mm" -o "$dest/blood-render"
cp "$obj/luau" "$dest/luau"
cp "$src/LICENSE.txt" "$dest/Luau-LICENSE.txt"
cp "$src/lua_LICENSE.txt" "$dest/Lua-LICENSE.txt"
