from __future__ import annotations

import unittest

from ci_retry import failed_in_infrastructure, infrastructure_step, retryable


def make_job(name: str, *failed_steps: str, conclusion: str = "failure") -> dict:
    return {
        "name": name,
        "conclusion": conclusion,
        "steps": [
            {"name": "Set up job", "conclusion": "success"},
            *({"name": step, "conclusion": "failure"} for step in failed_steps),
        ],
    }


GATE = make_job("CI Finished", "CI Result")
SETUP_RUST = "Run maplibre/martin/.github/actions/setup-rust@687f2eead2fe7b7d8f5d86c5d3e4c0fdc1a4fb5d"


class InfrastructureStepTest(unittest.TestCase):
    def test_setup_checkout_install_and_download_steps_are_infrastructure(self):
        for step in (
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
            "Set up QEMU",
            "Set up Docker Buildx",
            "Install and run Postgis",
            "Install sqlite3 and sqldiff",
            "Install Rust, just (and cargo-zigbuild for zig builds)",
            "Install rendering dependencies",
            "Install Mesa's software OpenGL driver",
            "Download build artifact build-x86_64-unknown-linux-gnu",
            "Download syft",
            "Restore the conformance suite image",
            "Start FreeBSD 15.1",
            "Post Run actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1",
            "Run actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1",
            "Run dorny/paths-filter@ceb8a2b8f2d89434be7ff52d3de7ec3738c5cc9d",
            "Run taiki-e/install-action@062d82859d20a0f57c83c675991076a8024f2d02",
            SETUP_RUST,
            "Run $/.github/actions/setup-rust",
            "Run ./.github/actions/setup-rust",
        ):
            with self.subTest(step=step):
                self.assertTrue(infrastructure_step(step))

    def test_build_test_and_check_steps_are_not_infrastructure(self):
        for step in (
            "CI Result",
            "Check auto-merge's squash message",
            "Check the commits",
            "Check the pull request's author",
            "Install the Debian package",
            "Run the unit tests",
            "Run rendering tests",
            "Unit Tests postgis:15-3.5-alpine sslmode=disable",
            "End-to-end tests against the linux/amd64 Docker image",
            "Build x86_64-unknown-linux-gnu (full)",
            "Publish to crates.io if crate's version is newer",
            "Run just clippy",
            "Run just ui::e2e",
            "Run just test-freebsd-binaries",
            "Run rustsec/audit-check@858dc40f52ca2b8570b7a997c1c4e35c6fc9a432",
            "Check Markdown URLs (same as \"just clippy-md\")",
            "Run maplibre/martin/.github/actions/upload-coverage@687f2eead2fe7b7d8f5d86c5d3e4c0fdc1a4fb5d",
            "Init database",
        ):
            with self.subTest(step=step):
                self.assertFalse(infrastructure_step(step))


class RetryableTest(unittest.TestCase):
    def test_a_run_that_failed_only_in_infrastructure_retries(self):
        for failed in (
            [SETUP_RUST],
            ["Install and run Postgis"],
            ["Initialize containers"],
            ["Run npx playwright install --with-deps chromium"],
            ["Install and run Postgis", "Post Run actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1"],
        ):
            with self.subTest(failed=failed):
                jobs = [
                    make_job("rust / Test on windows-latest", *failed),
                    make_job("rust / Lint the Rust code", conclusion="success"),
                    make_job("fuzz", conclusion="skipped"),
                    GATE,
                ]
                self.assertTrue(retryable(jobs))

    def test_infrastructure_failures_in_several_jobs_retry_together(self):
        jobs = [
            make_job("rust / Unit test the server (windows-latest)", SETUP_RUST),
            make_job("rust / Style rendering tests (windows-latest)", SETUP_RUST),
            GATE,
        ]
        self.assertTrue(retryable(jobs))

    def test_a_run_that_failed_outside_infrastructure_does_not_retry(self):
        windows = "rust / Test on windows-latest"
        for jobs in (
            [make_job(windows, "End-to-end tests")],
            [make_job(windows, "Install and run Postgis", "End-to-end tests")],
            [make_job(windows, "Install and run Postgis"), make_job("rust / Lint the Rust code", "Run just clippy")],
            [make_job(windows)],
        ):
            with self.subTest(jobs=jobs):
                self.assertFalse(retryable([*jobs, GATE]))

    def test_a_failed_squash_message_check_does_not_retry(self):
        gate = make_job("CI Finished", "Check auto-merge's squash message", "CI Result")
        self.assertFalse(retryable([make_job("rust / Test on windows-latest", SETUP_RUST), gate]))

    def test_a_gate_that_failed_alone_does_not_retry(self):
        self.assertFalse(retryable([GATE]))
        self.assertFalse(retryable([make_job("CI Finished", "Check auto-merge's squash message")]))

    def test_a_run_without_a_failed_gate_does_not_retry(self):
        self.assertFalse(retryable([make_job("rust / Test on windows-latest", SETUP_RUST)]))

    def test_a_run_with_an_unfinished_job_does_not_retry(self):
        for conclusion in ("cancelled", "timed_out", None):
            with self.subTest(conclusion=conclusion):
                jobs = [
                    make_job("rust / Test on windows-latest", SETUP_RUST),
                    make_job("rust / Lint the Rust code", conclusion=conclusion),
                    GATE,
                ]
                self.assertFalse(retryable(jobs))

    def test_a_job_without_a_failed_step_is_not_an_infrastructure_failure(self):
        self.assertFalse(failed_in_infrastructure(make_job("rust / Test on windows-latest")))
        self.assertFalse(failed_in_infrastructure({"name": "rust / Test on windows-latest", "steps": []}))


if __name__ == "__main__":
    unittest.main()
