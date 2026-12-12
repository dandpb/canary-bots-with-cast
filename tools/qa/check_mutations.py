"""Run release tests against isolated level-loss and XP-loss mutations."""

import ast
import os
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SOURCE = Path("deployment/wsl/release_checks.py")
SUITE = SOURCE.with_name("test_release_checks.py")
CENSUS = Path("deployment/brain/src/canary_brain/population_census.py")
GUARD = ast.parse(
    "any(a < b for a, b in zip(persisted, observed, strict=True))", mode="eval"
).body


def mutate(source: str, keep: int) -> str:
    """Leave just one comparison in final_save. Reject an ambiguous edit."""
    tree = ast.parse(source)
    matches = [
        (condition, i)
        for function in tree.body
        if isinstance(function, ast.FunctionDef) and function.name == "final_save"
        for condition in ast.walk(function)
        if isinstance(condition, ast.BoolOp) and isinstance(condition.op, ast.Or)
        for i, value in enumerate(condition.values)
        if ast.dump(value) == ast.dump(GUARD)
    ]
    if len(matches) != 1:
        sys.exit("Expected exactly one progress guard in final_save. Review mutations.")
    condition, i = matches[0]
    condition.values[i] = ast.parse(
        f"persisted[{keep}] < observed[{keep}]", mode="eval"
    ).body
    return ast.unparse(tree)


def run(label: str, files: dict[Path, str], baseline: set[str] | None = None):
    with tempfile.TemporaryDirectory(prefix="canary-mutation-") as directory:
        root = Path(directory)
        for relative, content in files.items():
            path = root / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content, encoding="utf-8")
        report = root / "report.xml"
        result = subprocess.run(
            [
                sys.executable,
                "-I",
                "-B",
                "-m",
                "pytest",
                "-q",
                "-p",
                "no:cacheprovider",
                "--tb=short",
                "--junitxml",
                str(report),
                str(SUITE),
            ],
            check=False,
            cwd=root,
            env=os.environ
            | {
                "PYTEST_DISABLE_PLUGIN_AUTOLOAD": "1",
                "PYTEST_ADDOPTS": "",
                "PYTEST_PLUGINS": "",
            },
            capture_output=True,
            text=True,
            timeout=60,
        )

        def fail(reason):
            sys.exit(f"{label}: {reason}\n{result.stdout}\n{result.stderr}")

        if result.returncode not in (0, 1) or not report.exists():
            fail(f"unexpected pytest exit {result.returncode}")
        cases = ET.parse(report).findall(".//testcase")
        names = {case.attrib["name"] for case in cases}
        if not names or len(names) != len(cases) or (baseline and names != baseline):
            fail("empty, duplicate or changed test selection")
        failed = []
        for case in cases:
            name = case.attrib["name"]
            if case.find("error") is not None or case.find("skipped") is not None:
                fail(f"unexpected error or skip in {name}")
            for failure in case.findall("failure"):
                if (
                    baseline is None
                    or name.partition("[")[0] != "test_require_progress_and_normal_exit"
                    or failure.get("message") != "Failed: DID NOT RAISE ValueError"
                ):
                    fail(f"unexpected failure in {name}")
                failed.append(name)
        if baseline is None:
            if result.returncode:
                fail("original suite failed")
            print(f"{label}: {len(names)} passed")
            return names
        if not failed or result.returncode != 1:
            fail("mutant survived")
        print(f"{label}: detected by {', '.join(failed)}")


def main():
    files = {p: (ROOT / p).read_text(encoding="utf-8") for p in (SOURCE, SUITE, CENSUS)}
    baseline = run("baseline", files)
    for label, keep in (("allow level loss", 1), ("allow XP loss", 0)):
        run(label, files | {SOURCE: mutate(files[SOURCE], keep)}, baseline)


if __name__ == "__main__":
    main()
