#!/usr/bin/env python3
# /// script
# requires-python = ">=3.10"
# dependencies = ["rdflib==7.6.0", "pyshacl==0.40.2"]
# ///
"""Check Company OS JSON-LD documents against the SHACL shapes.

    uv run scripts/ontology/validate_jsonld.py [file.jsonld ...]

With no file, checks the failure list and the memory export fixture. Exits 1 when
a document breaks a shape, or when no shape applies to it. Reads local files only:
the published context IRI resolves to the copy in docs/company-os.
"""

import json
import sys
from pathlib import Path

from pyshacl import validate
from rdflib import Dataset, Graph
from rdflib.namespace import RDF, SH

ROOT = Path(__file__).resolve().parents[2]
DOCS = ROOT / "docs/company-os"
CONTEXT_IRI = "https://permute.ai/hsm-ii/context/v1"
DEFAULTS = [DOCS / "hsm-ii-failures-v1.jsonld", ROOT / "tests/fixtures/memory_export.jsonld"]


def load(path: Path) -> Graph:
    document = json.loads(path.read_text())
    context = document.get("@context")
    if context == CONTEXT_IRI:
        document["@context"] = json.loads((DOCS / "hsm-ii-context-v1.jsonld").read_text())["@context"]
    elif not isinstance(context, dict):
        raise ValueError(f"unsupported @context {context!r}; expected {CONTEXT_IRI} or an inline object")
    # A top-level @id beside @graph makes a named graph, so read every graph.
    dataset = Dataset()
    dataset.parse(data=json.dumps(document), format="json-ld")
    merged = Graph()
    for subject, predicate, value, _ in dataset.quads():
        merged.add((subject, predicate, value))
    return merged


def main(paths: list[Path]) -> int:
    shapes = Graph().parse(DOCS / "hsm-ii-shapes-v1.ttl")
    targets = set(shapes.objects(None, SH.targetClass))
    failed = False
    for path in paths:
        graph = load(path)
        checked = {node for node, kind in graph.subject_objects(RDF.type) if kind in targets}
        conforms, _, report = validate(graph, shacl_graph=shapes)
        if not checked:
            failed = True
            print(f"FAIL {path}: no shape applies to anything in this document")
        elif not conforms:
            failed = True
            print(f"FAIL {path}\n{report}")
        else:
            print(f"ok   {path}: {len(checked)} nodes checked, {len(graph)} triples")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main([Path(arg) for arg in sys.argv[1:]] or DEFAULTS))
