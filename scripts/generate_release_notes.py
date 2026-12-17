#!/usr/bin/env python3
"""Generate GitHub Release markdown notes from CHANGELOG.md (with git-log fallback)."""

import os
import re
import subprocess
import sys


def run_git(args: list[str]) -> str:
    res = subprocess.run(["git", *args], capture_output=True, text=True)
    return res.stdout.strip() if res.returncode == 0 else ""


def extract_changelog_section(changelog_path: str, tag: str) -> str:
    if not os.path.isfile(changelog_path):
        return ""
    with open(changelog_path, "r", encoding="utf-8") as f:
        content = f.read()
    pattern = re.compile(
        rf"^##\s+\[?{re.escape(tag)}\]?.*?\n(.*?)(?=^##\s+|\Z)",
        flags=re.MULTILINE | re.DOTALL,
    )
    match = pattern.search(content)
    return match.group(1).strip() if match else ""


def build_release_notes(tag: str, repo: str, changelog_path: str = "CHANGELOG.md") -> str:
    prev_tag = run_git(["describe", "--tags", "--abbrev=0", f"{tag}^"])
    notes = extract_changelog_section(changelog_path, tag)

    if not notes:
        rev_range = f"{prev_tag}..{tag}" if prev_tag else tag
        raw = run_git(["log", rev_range, "--no-merges", "--pretty=format:%s (%h)"])
        bullets = [
            f"- {line}"
            for line in raw.splitlines()
            if line.strip() and not line.startswith("chore(release):")
        ]
        notes = "\n".join(bullets) if bullets else "- Maintenance and stability improvements."

    sections = [f"## What's New in {tag}", "", notes, ""]
    if prev_tag:
        sections.append(
            f"**Full Changelog**: https://github.com/{repo}/compare/{prev_tag}...{tag}"
        )
        sections.append("")

    sections.append(
        f"""## Installation

### macOS (Apple Silicon)
1. Download `Gitty-{tag}-macos-arm64.dmg` and drag **Gitty.app** into **Applications**.
2. Since this build is ad-hoc signed, if macOS Gatekeeper blocks the first launch, run:
   ```bash
   xattr -cr /Applications/Gitty.app
   ```
3. **CLI (`gitty .`)**: Click the `>_` icon in Gitty's top-right bar to install the `gitty` command.

### Windows (x64)
1. Download and run `Gitty-{tag}-windows-x64-setup.exe` (adds `gitty` CLI to `PATH` automatically), or extract `Gitty-{tag}-windows-x64-portable.zip`.
2. Requires [Git for Windows](https://git-scm.com/download/win) on `PATH`."""
    )
    return "\n".join(sections) + "\n"


def main() -> None:
    if len(sys.argv) < 2:
        sys.exit("Usage: generate_release_notes.py <tag> [owner/repo]")
    tag = sys.argv[1]
    repo = sys.argv[2] if len(sys.argv) >= 3 else os.environ.get("GITHUB_REPOSITORY", "iteron-me/gitty")
    print(build_release_notes(tag, repo), end="")


if __name__ == "__main__":
    main()
