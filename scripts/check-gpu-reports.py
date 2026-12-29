"""Validate reports produced by run-gpu-verification.ps1, including cross-field counts."""

import argparse
from collections import Counter
import json
from pathlib import Path

from jsonschema import Draft202012Validator


def check_report(path: Path, validator: Draft202012Validator) -> None:
    report = json.loads(path.read_text(encoding="utf-8-sig"))
    validator.validate(report)
    scenarios = report["scenarios"]
    counts = Counter(s["status"] for s in scenarios)
    counts["total"] = len(scenarios)
    if any(counts[key] != value for key, value in report["summary"].items()):
        raise ValueError(f"{path.name} has an inconsistent summary")
    for scenario in scenarios:
        if scenario["status"] != "passed":
            continue
        evidence = scenario.get("evidence", {})
        category = scenario["category"]
        if category in ("amf_hardware", "nvenc_hardware"):
            expected = evidence.get("expected_tests", [])
            if not expected or Counter(expected) != Counter(evidence.get("passed_tests", [])):
                raise ValueError(f"{path.name} has missing or unexpected test results")
            required = {"h264_amf", "hevc_amf"} if category == "amf_hardware" else {"hevc_nvenc"}
        elif category == "real_gpu_e2e":
            required = {"hevc_nvenc" if scenario["cuda_used"] else "hevc_amf"}
        else:
            continue
        if evidence.get("exit_code") != 0 or set(evidence.get("encoders", [])) != required:
            raise ValueError(f"{path.name} lacks verified output for {sorted(required)}")
    print(f"Validated {path.name}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    directory = parser.parse_args().directory
    schema_path = Path(__file__).resolve().parents[1] / "docs" / "verification-schema.json"
    schema = json.loads(schema_path.read_text(encoding="utf-8"))
    Draft202012Validator.check_schema(schema)
    validator = Draft202012Validator(schema)
    paths = sorted(directory.glob("verification-*.json"))
    if not paths:
        raise SystemExit(f"No verification reports in {directory}")
    for path in paths:
        check_report(path, validator)


if __name__ == "__main__":
    main()
