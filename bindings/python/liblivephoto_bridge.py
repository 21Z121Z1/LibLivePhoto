"""Thin subprocess adapter; media parsing and writing stay in the Rust executable."""
from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
from typing import Any


class LibLivePhotoError(RuntimeError):
    def __init__(self, report: dict[str, Any]):
        self.report = report
        self.code = report.get("error", {}).get("code", "cli_error")
        super().__init__(report.get("error", {}).get("message", "LibLivePhoto failed"))


class Client:
    def __init__(self, executable: str | os.PathLike[str] = "liblivephoto", *, timeout: float = 120):
        self.executable = os.fspath(executable)
        self.timeout = timeout

    def run(self, command: str, source: str | os.PathLike[str], **options: Any) -> dict[str, Any]:
        """Option names use underscores, e.g. max_time_error_ns=334; flags use True.

        Paths are separate argv entries, never shell text. An output directory must
        not already exist. JSON time/range strings are preserved without float conversion.
        """
        args = [self.executable, command, os.fspath(Path(source).resolve()), "--json"]
        for name, value in options.items():
            if value is None or value is False:
                continue
            args.append("--" + name.replace("_", "-"))
            if value is not True:
                args.append(os.fspath(value) if isinstance(value, os.PathLike) else str(value))
        process = subprocess.run(args, capture_output=True, text=True, timeout=self.timeout, check=False)
        text = process.stderr if process.returncode else process.stdout
        try:
            result = json.loads(text)
        except json.JSONDecodeError as exc:
            raise RuntimeError(f"LibLivePhoto returned non-JSON output (exit {process.returncode})") from exc
        if not isinstance(result, dict) or result.get("schema_version") != 1:
            raise RuntimeError("Unsupported LibLivePhoto JSON schema")
        if process.returncode:
            raise LibLivePhotoError(result)
        return result

    def inspect(self, source: str | os.PathLike[str], **options: Any) -> dict[str, Any]:
        return self.run("inspect", source, **options)

    def validate(self, source: str | os.PathLike[str], **options: Any) -> dict[str, Any]:
        return self.run("validate", source, **options)

    def plan(self, source: str | os.PathLike[str], target: str, **options: Any) -> dict[str, Any]:
        return self.run("plan", source, target=target, **options)

    def convert(self, source: str | os.PathLike[str], target: str, output: str | os.PathLike[str], **options: Any) -> dict[str, Any]:
        return self.run("convert", source, target=target, output=output, **options)

    def extract(self, source: str | os.PathLike[str], output: str | os.PathLike[str], **options: Any) -> dict[str, Any]:
        return self.run("extract", source, output=output, **options)
