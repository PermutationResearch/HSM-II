from .split import split_amount


def split_invoice(invoice, centres):
    """Return one invoice per cost centre. `centres` maps a name to its weight."""
    names, weights = list(centres), list(centres.values())
    parts = {name: {"centre": name, "lines": [], "tax": 0, "total": 0} for name in names}
    for line in invoice["lines"]:
        for name, cents in zip(names, split_amount(line["cents"], weights)):
            parts[name]["lines"].append({"text": line["text"], "cents": cents})
    for name, tax in zip(names, split_amount(invoice["tax"], weights)):
        part = parts[name]
        part["tax"] = tax
        part["total"] = tax + sum(line["cents"] for line in part["lines"])
    return [parts[name] for name in names]
