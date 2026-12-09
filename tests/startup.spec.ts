import { expect, test } from "@playwright/test";

for (const viewport of [
  { width: 1280, height: 800 },
  { width: 800, height: 480 },
  { width: 390, height: 844 },
]) {
  test(`local startup at ${viewport.width}×${viewport.height}`, async ({
    page,
  }, testInfo) => {
    await page.setViewportSize(viewport);
    const failures: string[] = [];
    page.on("pageerror", (error) => failures.push(error.message));
    page.on("console", (message) => {
      if (message.type() === "error") failures.push(message.text());
    });
    await page.route("**/*", (route) => {
      if (new URL(route.request().url()).origin !== "http://127.0.0.1:1421") {
        failures.push(`External request: ${route.request().url()}`);
        return route.abort();
      }
      return route.continue();
    });
    await page.goto("/", { waitUntil: "networkidle" });
    await expect(
      page.getByRole("heading", { name: "Welcome back!" }),
    ).toBeVisible();
    await expect(
      page.getByText("Runtime not connected", { exact: true }),
    ).toBeVisible();
    await expect(
      page.getByRole("link", { name: "Robot controls →" }),
    ).toBeVisible();
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    ).toBe(true);
    await page
      .locator("summary")
      .filter({ hasText: "About this kiosk" })
      .click();
    await expect(
      page.getByText("The local interface is available.", { exact: false }),
    ).toBeVisible();
    expect(failures).toEqual([]);
    const paint = await page.evaluate(() =>
      performance.getEntriesByType("paint").map(({ name, startTime }) => ({
        name,
        milliseconds: Math.round(startTime),
      })),
    );
    await testInfo.attach("browser-paint-timings", {
      body: JSON.stringify(paint),
      contentType: "application/json",
    });
    expect(
      await page
        .getByAltText("Sourccey Logo")
        .evaluate((image) => (image as HTMLImageElement).naturalWidth),
    ).toBeGreaterThan(0);
    await page.screenshot({
      path: testInfo.outputPath("home.png"),
      fullPage: true,
    });
  });
}

test("home and disclosure work with JavaScript disabled", async ({
  browser,
}) => {
  const context = await browser.newContext({ javaScriptEnabled: false });
  const page = await context.newPage();
  await page.goto("http://127.0.0.1:1421/");
  await expect(
    page.getByRole("heading", { name: "Welcome back!" }),
  ).toBeVisible();
  await page.locator("summary").filter({ hasText: "About this kiosk" }).click();
  await expect(
    page.getByText("The local interface is available.", { exact: false }),
  ).toBeVisible();
  await context.close();
});

test("the static server returns a proper missing-page response", async ({
  request,
}) => {
  expect((await request.get("/missing-page/")).status()).toBe(404);
});

test("update panel handles a browser preview without calling a robot service", async ({
  page,
}) => {
  await page.goto("/");
  await page.locator("summary").filter({ hasText: "Software updates" }).click();
  await expect(page.getByRole("status")).toHaveText(
    "Update checks are available on your robot.",
  );
  await expect(
    page.getByRole("button", { name: "Check for updates" }),
  ).toBeDisabled();
});

test("update installation requires maintenance authorization", async ({
  page,
}) => {
  await page.addInitScript(() => {
    Object.defineProperty(window, "isTauri", { value: true });
    const state = {
      state: "ready",
      message: "An update is ready to install.",
      version: "0.1.1",
      current_version: "0.1.0",
      configured: true,
      maintenance_ready: false,
    };
    Object.defineProperty(window, "__TAURI_INTERNALS__", {
      value: {
        invoke: async (command: string) => {
          if (command === "get_update_status") return state;
          throw new Error("An unauthorized update action was attempted.");
        },
      },
    });
  });
  await page.goto("/");
  await page.locator("summary").filter({ hasText: "Software updates" }).click();
  await expect(
    page.getByRole("button", { name: "Install and restart kiosk" }),
  ).toBeDisabled();
  await expect(
    page.getByText("Stop the robot and ask your administrator", {
      exact: false,
    }),
  ).toBeVisible();
});

test("an authorized update requests the fixed install job", async ({
  page,
}) => {
  await page.addInitScript(() => {
    const requests: string[] = [];
    Object.defineProperty(window, "requestedUpdates", { value: requests });
    Object.defineProperty(window, "isTauri", { value: true });
    Object.defineProperty(window, "__TAURI_INTERNALS__", {
      value: {
        invoke: async (command: string) => {
          if (command === "get_update_status")
            return {
              state: "ready",
              message: "An update is ready to install.",
              version: "0.1.1",
              current_version: "0.1.0",
              configured: true,
              maintenance_ready: true,
            };
          if (command === "station") throw new Error("No runtime");
          requests.push(command);
        },
      },
    });
  });
  await page.goto("/");
  await page.locator("summary").filter({ hasText: "Software updates" }).click();
  await page.getByRole("button", { name: "Install and restart kiosk" }).click();
  await expect(page.getByRole("status")).toHaveText(
    "Your update request has been queued.",
  );
  expect(
    await page.evaluate(
      () => Object.getOwnPropertyDescriptor(window, "requestedUpdates")?.value,
    ),
  ).toEqual(["install_update"]);
});

test("runtime repair and kiosk reinstall stay disabled without maintenance", async ({
  page,
}) => {
  await page.addInitScript(() => {
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        invoke: async (command: string) => {
          if (command === "station") throw Error("No runtime");
          if (command === "get_update_status")
            return {
              state: "idle",
              message: "Maintenance required",
              configured: true,
              maintenance_ready: false,
              runtime_target: { "lerobot-robot-sourccey": "a".repeat(40) },
            };
          throw Error("Unauthorized repair");
        },
      },
    });
  });
  await page.goto("/setup/");
  await expect(
    page.getByRole("button", {
      name: "Install / repair robot runtime",
      exact: true,
    }),
  ).toBeDisabled();
  await expect(
    page.getByRole("button", { name: "Reinstall current kiosk", exact: true }),
  ).toBeDisabled();
});

test("authorized runtime repair requests only its fixed background job", async ({
  page,
}) => {
  await page.addInitScript(() => {
    const requests: string[] = [];
    Object.assign(window, {
      requestedUpdates: requests,
      isTauri: true,
      __TAURI_INTERNALS__: {
        invoke: async (command: string) => {
          if (command === "station") throw Error("No runtime");
          if (command === "get_update_status")
            return {
              state: "idle",
              message: "Ready",
              configured: true,
              maintenance_ready: true,
              runtime_target: { "lerobot-robot-sourccey": "a".repeat(40) },
            };
          requests.push(command);
        },
      },
    });
  });
  await page.goto("/setup/");
  await page
    .getByRole("button", {
      name: "Install / repair robot runtime",
      exact: true,
    })
    .click();
  expect(
    await page.evaluate(() => Reflect.get(window, "requestedUpdates")),
  ).toEqual(["repair_robot_runtime"]);
});
