"""Validate real runner JUnit output without accepting skipped or empty suites."""

import sys
import xml.etree.ElementTree as ET


def main(paths):
    if len(paths) != 1:
        raise ValueError("one JUnit report path is required")
    root = ET.parse(paths[0]).getroot()
    if root.tag not in ("testsuites", "testsuite"):
        raise ValueError("unsupported JUnit report root")
    cases = list(root.iter("testcase"))
    if not cases:
        raise ValueError("report selected zero tests")
    if any(case.find("skipped") is not None for case in cases):
        raise ValueError("skipped tests are not full-suite evidence")
    if any(case.find("failure") is not None or case.find("error") is not None for case in cases):
        raise ValueError("report contains failed tests")
    for suite in root.iter():
        if suite.tag in ("testsuites", "testsuite"):
            for key in ("skipped", "failures", "errors"):
                if int(suite.get(key, "0")):
                    raise ValueError(f"report declares {key}")
    print(f"ci-test-report: verified {len(cases)} tests; zero skipped or failed")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except (OSError, ValueError, ET.ParseError) as error:
        print(f"ci-test-report: {error}", file=sys.stderr)
        sys.exit(1)
