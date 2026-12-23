#!/usr/bin/env python3
"""Report local device visibility without claiming an attestation has passed."""

import json
import os
import platform
import stat


def device_state(path, stat_fn=os.stat):
    try:
        metadata = stat_fn(path)
    except FileNotFoundError:
        return "absent"
    except OSError:
        return "unknown"
    return "present" if stat.S_ISCHR(metadata.st_mode) else "not_character_device"


def probe(stat_fn=os.stat, system=platform.system, machine=platform.machine):
    paths = {
        "tdx_guest": "/dev/tdx_guest",
        "tdx_guest_hyphenated": "/dev/tdx-guest",
        "sev_snp_guest": "/dev/sev-guest",
        "nvidia_gpu": "/dev/nvidia0",
    }
    return {
        "schema": "owned-attestation-readiness/v1",
        "system": system(),
        "architecture": machine(),
        "devices": {name: device_state(path, stat_fn) for name, path in paths.items()},
        "attestation": "not_verified",
        "note": "Device visibility does not verify hardware, workload, GPU security, or encrypted transport.",
    }


if __name__ == "__main__":
    print(json.dumps(probe(), sort_keys=True))
