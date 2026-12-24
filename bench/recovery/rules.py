"""Interpreter for the bounded, integer-only hard benchmark answer format."""
import ast
import operator as op

BINARY = {ast.Add: op.add, ast.Sub: op.sub, ast.Mult: op.mul, ast.FloorDiv: op.floordiv,
          ast.Mod: op.mod, ast.BitAnd: op.and_, ast.BitOr: op.or_, ast.BitXor: op.xor,
          ast.LShift: op.lshift, ast.RShift: op.rshift}
UNARY = {ast.Invert: op.invert, ast.USub: op.neg, ast.UAdd: op.pos, ast.Not: op.not_}
COMP = {ast.Lt: op.lt, ast.LtE: op.le, ast.Gt: op.gt, ast.GtE: op.ge, ast.Eq: op.eq, ast.NotEq: op.ne}
CALLS = {"min": min, "max": max, "abs": abs}


def validate(nodes, in_loop=False):
    for stmt in nodes:
        if isinstance(stmt, ast.For):
            if (in_loop or stmt.orelse or not isinstance(stmt.target, ast.Name)
                    or not isinstance(stmt.iter, ast.Call) or not isinstance(stmt.iter.func, ast.Name)
                    or stmt.iter.func.id != "range" or not 1 <= len(stmt.iter.args) <= 3):
                raise ValueError("expected one level of for loops over range")
            validate(stmt.body, True)
        elif isinstance(stmt, ast.If):
            validate(stmt.body, in_loop)
            validate(stmt.orelse, in_loop)
        elif isinstance(stmt, ast.Assign):
            if len(stmt.targets) != 1 or not isinstance(stmt.targets[0], ast.Name):
                raise ValueError("assign to a single name")
        elif isinstance(stmt, (ast.Break, ast.Continue)) and in_loop:
            continue
        elif not isinstance(stmt, ast.Return) or stmt.value is None:
            raise ValueError("unsupported statement")


def parse(rule, limit, bits=96):
    if not isinstance(rule, str) or not rule or len(rule) > 2400:
        raise ValueError("missing or oversized body")
    tree = ast.parse(rule)
    validate(tree.body)
    allowed = (ast.Module, ast.Return, ast.For, ast.If, ast.Assign, ast.Break, ast.Continue,
               ast.Name, ast.Load, ast.Store, ast.Constant, ast.IfExp, ast.BinOp, ast.UnaryOp,
               ast.Compare, ast.Call, ast.BoolOp, ast.And, ast.Or, *BINARY, *UNARY, *COMP)
    for i, node in enumerate(ast.walk(tree)):
        if i >= limit or not isinstance(node, allowed):
            raise ValueError("unsupported syntax or oversized body")
        if isinstance(node, ast.Constant) and (type(node.value) is not int or node.value.bit_length() > bits):
            raise ValueError("invalid integer")
        if isinstance(node, ast.Call) and (not isinstance(node.func, ast.Name)
                                          or node.func.id not in (*CALLS, "range") or node.keywords):
            raise ValueError("invalid call")
    return tree.body


def expr(node, env, cap=(96, 63)):
    """Evaluate one expression; cap is (largest bit length, largest shift)."""
    if isinstance(node, ast.Name):
        return env[node.id]
    if isinstance(node, ast.Constant):
        return node.value
    if isinstance(node, ast.IfExp):
        return expr(node.body if expr(node.test, env, cap) else node.orelse, env, cap)
    if isinstance(node, ast.BoolOp):
        for child in node.values:
            result = expr(child, env, cap)
            if bool(result) == isinstance(node.op, ast.Or):
                break
        return result
    if isinstance(node, ast.Compare):
        left = expr(node.left, env, cap)
        for cmp, right in zip(node.ops, node.comparators):
            value = expr(right, env, cap)
            if not COMP[type(cmp)](left, value):
                return 0
            left = value
        return 1
    if isinstance(node, ast.UnaryOp):
        result = UNARY[type(node.op)](expr(node.operand, env, cap))
    elif isinstance(node, ast.BinOp):
        a, b = expr(node.left, env, cap), expr(node.right, env, cap)
        if isinstance(node.op, (ast.LShift, ast.RShift)) and not 0 <= b <= cap[1]:
            raise ValueError(f"shift outside 0..{cap[1]}")
        result = BINARY[type(node.op)](a, b)
    elif isinstance(node, ast.Call):
        result = CALLS[node.func.id](*(expr(arg, env, cap) for arg in node.args))
    else:
        raise ValueError("unsupported expression")
    if result.bit_length() > cap[0]:
        raise ValueError("integer limit exceeded")
    return int(result)


def block(nodes, env, cap=(96, 63)):
    for stmt in nodes:
        if isinstance(stmt, ast.Return):
            return expr(stmt.value, env, cap)
        if isinstance(stmt, ast.Assign):
            env[stmt.targets[0].id] = expr(stmt.value, env, cap)
        elif isinstance(stmt, ast.If):
            result = block(stmt.body if expr(stmt.test, env, cap) else stmt.orelse, env, cap)
            if result is not None:
                return result
        elif isinstance(stmt, ast.For):
            items = range(*(expr(arg, env, cap) for arg in stmt.iter.args))
            if len(items) > 64:
                raise ValueError("loop exceeds 64 iterations")
            for i in items:
                env[stmt.target.id] = i
                result = block(stmt.body, env, cap)
                if result is ast.Break:
                    break
                if result is not None and result is not ast.Continue:
                    return result
        else:
            return type(stmt)
    return None


def evaluate(rule, size, limit=700, bits=96, shift=63):
    body = parse(rule, limit, bits)
    outputs = []
    for x in range(size):
        try:
            value = block(body, {"x": x}, (bits, shift))
            if type(value) is not int:
                raise ValueError("no return")
        except (ArithmeticError, ValueError, KeyError, TypeError) as error:
            raise ValueError(f"x={x}: {error}") from error
        outputs.append(value)
    return outputs
