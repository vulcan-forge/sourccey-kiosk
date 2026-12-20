import { test, expect } from "@playwright/test";

test.use({ viewport: { width: 800, height: 480 } });
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    let mode = "idle";
    let report: Record<string, unknown> | null = null;
    const actions: Record<string, unknown>[] = [];
    Object.assign(window, {
      isTauri: true,
      actions,
      __TAURI_INTERNALS__: {
        invoke: async (
          _cmd: string,
          { input }: { input?: Record<string, unknown> },
        ) => {
          if (!input) return {};
          actions.push(input);
          switch (input.op) {
            case "status":
              return {
                mode: Reflect.get(window, "mode") || mode,
                protocol: 1,
                epoch: Reflect.get(window, "epoch") || "one",
                sample: { control: { actions_enabled: false, owner: null } },
                maintenance_handoff: true,
                maintenance_available: !Reflect.get(window, "legacy"),
                maintenance: report,
              };
            case "calibration":
              return { left: { saved: true }, right: { saved: false } };
            case "qa":
            case "full":
            case "calibrate":
              mode = input.op;
              report = {
                job: mode,
                stage: "Checking IMU",
                result: "running",
                error: "",
              };
              return { session: "job-token" };
            case "stop":
              mode = "idle";
              Reflect.deleteProperty(window, "mode");
              if (report) report.result = "cancelled";
              return {};
            case "system":
              return { thermal: {}, devices: {} };
            default:
              return {};
          }
        },
      },
    });
  });
});

test("missing calibration opens the CAD guide without starting hardware", async ({
  page,
}) => {
  await page.goto("/robot/");
  await page.getByRole("link", { name: /Check calibration/ }).click();
  await expect(
    page.getByRole("heading", { name: "Match this pose" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "arm insert" }).click();
  await expect(page.getByRole("img", { name: /Top view/ })).toBeInViewport({
    ratio: 1,
  });
  await page.getByRole("button", { name: "Close dialog" }).click();
  const pose = page.getByRole("img", { name: /Front view/ });
  await expect(pose).toBeInViewport({ ratio: 1 });
  await expect(pose).toHaveAttribute("src", /^data:image\/webp;base64,/);
  await expect
    .poll(() => pose.evaluate((el) => (el as HTMLImageElement).naturalWidth))
    .toBe(640);
  await expect(page.getByRole("button", { name: "Advanced" })).toBeInViewport({
    ratio: 1,
  });
  await page.getByRole("button", { name: "Calibrate", exact: true }).click();
  const start = page.getByRole("button", { name: "Start calibration" });
  await expect(start).toBeDisabled();
  await page.getByRole("checkbox").check();
  await start.click();
  await expect(page.getByRole("button", { name: "Stop now" })).toBeEnabled();
  await expect
    .poll(() =>
      page.evaluate(() =>
        Reflect.get(window, "actions").filter((a: { op: string }) =>
          ["qa", "full", "calibrate"].includes(a.op),
        ),
      ),
    )
    .toEqual([
      {
        op: "calibrate",
        epoch: "one",
        confirmed: true,
        poseReady: true,
        motionReady: false,
        resetAcknowledged: false,
      },
    ]);
});

test("full calibration requires advanced warning and rejects stale confirmation", async ({
  page,
}) => {
  await page.goto("/robot/calibrate/");
  await page.getByRole("button", { name: "Advanced" }).click();
  await expect(
    page.getByRole("heading", { name: /Experts only/ }),
  ).toBeVisible();
  const button = page.getByRole("button", { name: "Reset and calibrate" });
  await expect(button).toBeDisabled();
  await page.getByRole("checkbox").check();
  await expect(button).toBeEnabled();
  await page.evaluate(() => Reflect.set(window, "epoch", "two"));
  await expect(button).toBeDisabled();
  await page.getByRole("button", { name: "Cancel" }).click();
  expect(
    await page.evaluate(() =>
      Reflect.get(window, "actions").some(
        (a: { op: string }) => a.op === "full",
      ),
    ),
  ).toBe(false);
});

test("QA pauses observation, requires clearance and keeps stop within reach", async ({
  page,
}) => {
  await page.goto("/settings/qa/");
  await expect(
    page.getByRole("link", { name: /QA Robot motion/ }),
  ).toBeInViewport({ ratio: 1 });
  await page.evaluate(() => Reflect.set(window, "mode", "observe"));
  await expect(page.getByText(/Pause observations/)).toHaveCount(0);
  await expect(page.locator(".pose-steps li")).toHaveCount(3);
  await page.getByRole("button", { name: "Run QA" }).click();
  const start = page.getByRole("button", { name: "Start QA" });
  await expect(start).toBeDisabled();
  await expect(page.getByText("Full reset included.")).toBeVisible();
  await expect(start).toBeInViewport({ ratio: 1 });
  await page.getByRole("checkbox").check();
  await start.click();
  await expect(page.getByText("Checking IMU")).toBeVisible();
  await expect
    .poll(() =>
      page.evaluate(() =>
        Reflect.get(window, "actions").some(
          (a: { op: string; session: string }) =>
            a.op === "maintenancePulse" && a.session === "job-token",
        ),
      ),
    )
    .toBe(true);
  const stop = page.getByRole("button", { name: "Stop now" });
  await expect(stop).toBeInViewport({ ratio: 1 });
  await stop.click();
  await expect(page.getByText("Robot QA cancelled")).toBeVisible();
});

test("maintenance remains unavailable with active actions or an old service", async ({
  page,
}) => {
  await page.goto("/settings/qa/");
  await page.evaluate(() => Reflect.set(window, "mode", "remote"));
  await expect(page.getByText(/Stop the active/)).toBeVisible();
  await expect(page.getByRole("button", { name: "Run QA" })).toBeDisabled();
  await page.evaluate(() =>
    Object.assign(window, { legacy: true, mode: "idle" }),
  );
  await expect(page.getByText(/Update the robot runtime/)).toBeVisible();
  await expect(page.getByRole("button", { name: "Run QA" })).toBeDisabled();
});

for (const route of ["/robot/calibrate/", "/settings/qa/"]) {
  test(
    "Pi pose guide loads offline during observations " + route,
    async ({ page }, testInfo) => {
      await page.setViewportSize({ width: 1024, height: 600 });
      await page.addInitScript(() => Reflect.set(window, "mode", "observe"));
      await page.route("**/*.webp", (request) => request.abort());
      await page.goto(route);
      const pose = page.getByRole("img", { name: /Front view/ });
      await expect
        .poll(() =>
          pose.evaluate((el) => (el as HTMLImageElement).naturalWidth),
        )
        .toBe(640);
      await expect(pose).toBeInViewport({ ratio: 1 });
      expect((await pose.boundingBox())?.width).toBeGreaterThan(180);
      await expect(
        page.getByRole("button", { name: /^(Run QA|Calibrate)$/ }),
      ).toBeEnabled();
      await expect(
        page.getByText("Align each gripper with its arm."),
      ).toBeVisible();
      await expect(page.getByText(/observations/i)).toHaveCount(0);
      await page.screenshot({ path: testInfo.outputPath("guide.png") });
      await expect(page.locator(".pose-steps li").first()).toHaveText(
        "Align each shoulder pan with the arm insert.",
      );
      await page.getByRole("button", { name: "arm insert" }).click();
      const overhead = page.getByRole("img", { name: /Top view/ });
      await expect(overhead).toHaveAttribute(
        "src",
        /^data:image\/webp;base64,/,
      );
      await expect
        .poll(() =>
          overhead.evaluate((el) => (el as HTMLImageElement).naturalWidth),
        )
        .toBe(1280);
      await expect(overhead).toBeInViewport({ ratio: 1 });
      await page.screenshot({ path: testInfo.outputPath("overhead.png") });
      await page.setViewportSize({ width: 800, height: 480 });
      await expect(overhead).toBeInViewport({ ratio: 1 });
      await expect(
        page.getByRole("dialog").getByText(/Face Sourccey/),
      ).toBeInViewport({ ratio: 1 });
      expect(
        await page.evaluate(() =>
          Reflect.get(window, "actions").some((a: { op: string }) =>
            ["qa", "full", "calibrate", "stop"].includes(a.op),
          ),
        ),
      ).toBe(false);
    },
  );
}
