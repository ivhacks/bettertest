"""Browser tests with Playwright: two tests of a small page, both traced, one of them failing on
purpose. The task publishes Playwright's HTML report with playwright(), so its page opens the
report at the failed test, its trace a click away and the log under it, and the passing test one
"next" further.

The tests and their config are written into the container here; npm fetches @playwright/test at the
version of the image, whose browsers it drives.
"""

from bettertest import Labels, Stage, playwright, run, task, tests


class Label(Labels):
    x86 = "x86"


IMAGE = "mcr.microsoft.com/playwright:v1.65.1-noble"

CONFIG = """
module.exports = {
  testDir: "tests",
  expect: { timeout: 2000 },
  reporter: [["list"], ["html", { open: "never" }], ["json", { outputFile: "results.json" }]],
  use: { trace: "on" },
};
"""

TESTS = """
const { test, expect } = require("@playwright/test");

const PAGE = `<!doctype html><title>Counter</title>
<button>Add one</button> <output>0</output>
<script>
  document.querySelector("button").onclick = () => {
    const shown = document.querySelector("output");
    shown.textContent = Number(shown.textContent) + 1;
  };
</script>`;

test.beforeEach(async ({ page }) => {
  await page.setContent(PAGE);
});

test("a click adds one", async ({ page }) => {
  await page.getByRole("button", { name: "Add one" }).click();
  await expect(page.locator("output")).toHaveText("1");
});

test("two clicks add three", async ({ page }) => {
  await page.getByRole("button", { name: "Add one" }).click();
  await page.getByRole("button", { name: "Add one" }).click();
  await expect(page.locator("output")).toHaveText("3");
});
"""


def write(path: str, text: str) -> None:
    run(f"cat > {path} <<'EOF'\n{text}\nEOF")


class Test(Stage):
    @task(image=IMAGE, labels=[Label.x86], timeout=600)
    def browser():
        run("mkdir -p /e2e/tests")
        write("/e2e/playwright.config.js", CONFIG)
        write("/e2e/tests/counter.spec.js", TESTS)
        run(
            "cd /e2e && npm init -y > /dev/null && npm install --no-audit --no-fund @playwright/test@1.65.1"
        )
        # Failing tests still leave a report, which is published before they fail the task.
        run("cd /e2e && npx playwright test || true")
        playwright("/e2e/playwright-report")
        counts = run(
            "cd /e2e && node -p \"const s = require('./results.json').stats;"
            " [s.expected + s.unexpected + s.flaky, s.unexpected].join(' ')\""
        )
        total, failed = map(int, counts.split())
        tests(total=total, failed=failed)
        if failed:
            raise SystemExit(f"{failed} of {total} browser tests failed")
