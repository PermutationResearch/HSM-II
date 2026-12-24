"""Four original x86-64 routines written by hand for the zerolang pilot.

Each routine takes rdi = buf, rsi = len, rdx = seed, returns rax, reads only
buf[0 .. len-1] and touches only caller-saved registers. The bytes live in
handwritten/<name>/code.hex; an assembler encoded the instructions as written
and no compiler chose any of them. The functions here are separate Python
statements of the intended behaviour, and the *_RULE strings are reference
answers in the bench's rule language for the two-byte probe inputs.
"""
M32, M64 = 2**32 - 1, 2**64 - 1
NIBBLES = 0x7D3A91F4C6E2B508
GOLDEN = 0x9E3779B9
MIXER = 0xD6E8FEB86659FD93


def rol(value, count, width):
    mask = (1 << width) - 1
    return ((value << count) | (value >> (width - count))) & mask


def nibble_mix(data, seed):
    """Look both nibbles up in a table packed into one 64-bit constant."""
    h = seed & M32
    for b in data:
        v = ((NIBBLES >> 4 * (b & 15)) & 15) << 4 | (NIBBLES >> 4 * (b >> 4)) & 15
        h = ((rol(h, 5, 32) ^ v) + 47 * b) & M32
    return h


def carry_fold(data, seed):
    """Add the byte to all four lanes; the carry out decides a second state's mix."""
    a, c = seed & M32, seed >> 32
    for b in data:
        total = a + b * 0x01010101
        a = total & M32
        c = (5 * (c ^ (GOLDEN if total > M32 else 0)) + a) & M32
    return c << 32 | a


def bit_walk(data, seed):
    """A three-state machine over each byte's bits, least significant first."""
    a, s = seed & M32, 0
    for b in data:
        for j in range(8):
            bit = b >> j & 1
            if s == 0:
                a, s = ((3 * a + 1) & M32, 1) if bit else (rol(a, 31, 32), 0)
            elif s == 1:
                a, s = ((a + 0x1F3) & M32, 2) if bit else (a ^ a >> 3, 0)
            else:
                a, s = ((5 * a) & M32, 0) if bit else (a ^ 0xA5A5, 1)
    return a << 2 | s


def log_rotate(data, seed):
    """Fold a 128-bit product, then rotate by the top bit position of h ^ byte."""
    h = seed
    for b in data:
        k = ((h ^ b) | 1).bit_length() - 1
        product = ((h + b) & M64) * MIXER
        h = rol((product >> 64) ^ (product & M64), k, 64)
    return h


NIBBLE_RULE = f"""h = {{seed}}
for i in range(2):
    b = (x >> (8 * i)) % 256
    v = ((({NIBBLES} >> (4 * (b % 16))) % 16) << 4) | (({NIBBLES} >> (4 * (b // 16))) % 16)
    h = (((((h << 5) | (h >> 27)) % 4294967296) ^ v) + 47 * b) % 4294967296
return h"""
CARRY_RULE = f"""a = {{low}}
c = {{high}}
for i in range(2):
    s = a + ((x >> (8 * i)) % 256) * 16843009
    a = s % 4294967296
    c = (5 * (c ^ ({GOLDEN} if s > 4294967295 else 0)) + a) % 4294967296
return c * 4294967296 + a"""
BIT_RULE = """a = {seed}
s = 0
for j in range(16):
    t = (x >> j) % 2
    if s == 0:
        if t:
            a = (3 * a + 1) % 4294967296
            s = 1
        else:
            a = (a >> 1) | ((a % 2) << 31)
    elif s == 1:
        if t:
            a = (a + 499) % 4294967296
            s = 2
        else:
            a = a ^ (a >> 3)
            s = 0
    elif t:
        a = (5 * a) % 4294967296
        s = 0
    else:
        a = a ^ 42405
        s = 1
return a * 4 + s"""
_LOG_STEP = f"""v = (h ^ b) | 1
k = 0
for i in range(63, -1, -1):
    if v >> i:
        k = i
        break
p = ((h + b) % 18446744073709551616) * {MIXER}
v = (p >> 64) ^ (p % 18446744073709551616)
h = ((v << k) | (v >> (64 - k))) % 18446744073709551616
"""
LOG_RULE = "h = {seed}\nb = x % 256\n" + _LOG_STEP + "b = x // 256\n" + _LOG_STEP + "return h"

# name: (pinned code.hex SHA-256, oracle, seed generator, reference rule)
ROUTINES = {
    "nibble_mix": ("2bb213f25e6ffac94ce1fd76961fea57d5b56883e2784ca011aee897474887d2",
                   nibble_mix, lambda rng: rng.getrandbits(32), NIBBLE_RULE.format),
    "carry_fold": ("9c0d9f1e3a89b64f29a6f8e523f5a65cc2e1bb58af6062850d5e289aa5a6a654",
                   carry_fold, lambda rng: rng.getrandbits(64),
                   lambda seed: CARRY_RULE.format(low=seed & M32, high=seed >> 32)),
    "bit_walk": ("8915b382a2fef190e2cba7de660f42e268fafd19b059133159e783f6ba90b91c",
                 bit_walk, lambda rng: rng.getrandbits(32), BIT_RULE.format),
    "log_rotate": ("f4c1b64bd9810b5f4ebbed9fe19b840a5a272370c3aec287ff2fc43219f7a3b0",
                   log_rotate, lambda rng: rng.getrandbits(64), LOG_RULE.format),
}
