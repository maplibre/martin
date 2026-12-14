#!/usr/bin/env python3
"""Rerun a failed CI run once when only infrastructure steps failed.

Based on maplibre/mln-rs's tools/ci/retry.py.
"""

from __future__ import annotations

import json
import os
import re
import subprocess

# The required check, and its only step that fails because another job failed.
# Its other steps, such as the check of auto-merge's squash message, are real checks.
GATE = "CI Finished"
GATE_STEP = "CI Result"

# Steps that provision the runner, check out code, install tools, pull images or
# artifacts, or boot a VM. A failure here says nothing about the code under test,
# so a single rerun is worth its cost. Every other step fails the run for good.
INFRASTRUCTURE_STEPS = {
    "Set up job",
    "Complete job",
    "Initialize containers",
    "Stop containers",
    "Checkout sources",
    "Checkout repository",
    "Check out the author check",
    "Setup Node.js",
    "Login to GitHub Docker registry",
    "Run npm clean-install --no-fund",
    "Run npx playwright install --with-deps chromium",
    "Run docker pull ghcr.io/maplibre/martin:nightly",
    "Upload to GitHub code coverage",
}
INFRASTRUCTURE_PREFIXES = (
    "Set up ",
    "Install ",
    "Download ",
    "Restore ",
    "Start FreeBSD ",
    "Post ",
    "Run actions/checkout@",
    "Run dorny/paths-filter@",
    "Run taiki-e/install-action@",
)
# Steps the prefixes match that test what this repository builds.
NOT_INFRASTRUCTURE_STEPS = {
    "Install the Debian package",
}
# GitHub reports unnamed `$/` composite action steps as
# `Run <owner>/<repo>/.github/actions/<name>@<sha>`, while `./` stays local.
INFRASTRUCTURE_LOCAL_ACTION_RE = re.compile(
    r"^Run (?:[.$]|[^/\s]+/[^/\s]+)/\.github/actions/setup-rust(?:@|$)"
)


def infrastructure_step(name: str) -> bool:
    if name in NOT_INFRASTRUCTURE_STEPS:
        return False
    return (
        name in INFRASTRUCTURE_STEPS
        or name.startswith(INFRASTRUCTURE_PREFIXES)
        or bool(INFRASTRUCTURE_LOCAL_ACTION_RE.match(name))
    )


def failed_steps(job: dict) -> list[str]:
    return [
        step["name"]
        for step in job.get("steps", [])
        if step.get("conclusion") == "failure"
    ]


def failed_in_infrastructure(job: dict) -> bool:
    failed = failed_steps(job)
    # A job with no failed step timed out or lost its runner. A timeout can be
    # a hung test, so it does not count as infrastructure.
    return bool(failed) and all(infrastructure_step(name) for name in failed)


def retryable(jobs: list[dict]) -> bool:
    if any(job["conclusion"] not in {"success", "failure", "skipped"} for job in jobs):
        return False
    failed = [job for job in jobs if job["conclusion"] == "failure"]
    gates = [job for job in failed if job["name"] == GATE]
    primary = [job for job in failed if job["name"] != GATE]
    return (
        len(gates) == 1
        and failed_steps(gates[0]) == [GATE_STEP]
        and bool(primary)
        and all(failed_in_infrastructure(job) for job in primary)
    )


def gh_api(*args: str) -> str:
    return subprocess.check_output(["gh", "api", *args], text=True)  # noqa: S603, S607


def retry_failed_run(repository: str, run_id: str) -> None:
    path = f"repos/{repository}/actions/runs/{run_id}"
    run = json.loads(gh_api(path))
    if run["run_attempt"] != 1:
        print("This run already has a retry.")
        return
    # A rerun joins the concurrency group of its branch, where it would cancel
    # the newer run of a pull request that was pushed to since.
    newest = json.loads(
        gh_api(
            "--method",
            "GET",
            f"repos/{repository}/actions/workflows/{run['workflow_id']}/runs",
            "-f",
            f"branch={run['head_branch']}",
            "-f",
            f"event={run['event']}",
            "-f",
            "per_page=1",
        )
    )["workflow_runs"]
    if newest and newest[0]["id"] != run["id"]:
        print("A newer run of this branch exists.")
        return
    pages = json.loads(
        gh_api("--paginate", "--slurp", f"{path}/attempts/1/jobs?per_page=100")
    )
    if not retryable([job for page in pages for job in page["jobs"]]):
        print("This run failed outside the infrastructure steps.")
        return
    gh_api("--method", "POST", f"{path}/rerun-failed-jobs")
    print("Rerunning the failed jobs.")


if __name__ == "__main__":
    # A retry is an optimization; an API failure leaves the run for a person.
    retry_failed_run(os.environ["GITHUB_REPOSITORY"], os.environ["CI_RUN_ID"])
