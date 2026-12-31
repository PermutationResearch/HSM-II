// Stateful Luau worker. Only the supervising process can supply host results.
// No CLI require, shell, filesystem, package loader or secret store is installed.
#include "Luau/Compiler.h"
#include "lua.h"
#include "lualib.h"
#include <iostream>
#include <fstream>
#include <string>
#include <unistd.h>

static int compile(lua_State *L, const std::string &source, const char *name) {
    std::string bytecode = Luau::compile(source);
    return luau_load(L, name, bytecode.data(), bytecode.size(), 0);
}

static int load(lua_State *L) {
    size_t size;
    const char *s = luaL_checklstring(L, 1, &size);
    if (compile(L, std::string(s, size), "=window")) lua_error(L);
    return 1;
}

static int host(lua_State *L) {
    size_t n;
    const char *data = luaL_checklstring(L, 1, &n);
    if (n > 1048576) luaL_error(L, "host request exceeds 1 MiB");
    std::cout << '?' << std::string(data,n) << std::endl;
    std::string result;
    if (!std::getline(std::cin, result)) _exit(1);
    if (compile(L, result, "=reply")) lua_error(L);
    lua_call(L,0,1);
    return 1;
}

static int quiet(lua_State *) { return 0; }

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    std::ifstream input(argv[1]);
    if (!input) return 3;
    std::string boot((std::istreambuf_iterator<char>(input)), {});
    lua_State *L = luaL_newstate();
    luaL_openlibs(L);
    lua_pushcfunction(L, host, "host"); lua_setglobal(L, "__host");
    lua_pushcfunction(L, load, "compile"); lua_setglobal(L, "__compile");
    lua_pushcfunction(L, quiet, "print"); lua_setglobal(L, "print");
    luaL_sandbox(L);
    luaL_sandboxthread(L);
    if (compile(L, boot, "=blood") || lua_pcall(L,0,1,0)) {
        std::cerr << lua_tostring(L,-1) << std::endl;
        return 4;
    }
    std::string line;
    while (std::getline(std::cin,line)) {
        alarm(18);
        lua_pushvalue(L,1);
        if (compile(L, line, "=request") || lua_pcall(L,0,1,0) || lua_pcall(L,1,1,0)) {
            std::string err = lua_tostring(L,-1) ? lua_tostring(L,-1) : "Luau error";
            for (char &c : err) if (c == '\r' || c == '\n') c = ' ';
            std::cout << '!' << err << std::endl;
        } else {
            std::cout << '=' << lua_tostring(L,-1) << std::endl;
        }
        lua_settop(L,1);
        alarm(0);
    }
    lua_close(L);
}
