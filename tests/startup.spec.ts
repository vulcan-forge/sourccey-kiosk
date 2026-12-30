import { expect, test } from "@playwright/test";
import { version } from "../package.json";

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
      page.getByRole("heading", { name: "Welcome back." }),
    ).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Open battery details" }),
    ).toContainText("Loading…");
    await expect(
      page.getByRole("link", { name: "Robot controls →" }),
    ).toHaveCount(0);
    const badge = page.getByLabel("Kiosk version");
    await expect(badge).toHaveText(`v${version}`);
    await expect(badge).toBeInViewport();
    const bounds = await badge.boundingBox();
    expect(bounds!.x + bounds!.width).toBeGreaterThan(viewport.width - 32);
    expect(bounds!.y + bounds!.height).toBeGreaterThan(viewport.height - 32);
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    ).toBe(true);
    const devices = page.locator(".hardware-connection");
    await expect(devices).toHaveCount(0);
    await page
      .locator("summary")
      .filter({ hasText: "Hardware connections" })
      .click();
    await expect(page.getByLabel("Hardware connection status")).toBeVisible();
    await expect(devices.first()).toBeVisible();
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
    await page.locator(".hardware-summary").click();
    await expect(devices).toHaveCount(0);
  });
}

test("hardware opens when tapped before hydration", async ({ page }) => {
  let release!: () => void;
  const ready = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/*.js", async (route) => {
    await ready;
    await route.continue();
  });
  try {
    await page.goto("/", { waitUntil: "commit" });
    await page.locator(".hardware-summary").click();
    await expect(page.locator("details.hardware")).toHaveAttribute("open", "");
  } finally {
    release();
  }
  await expect(page.locator(".hardware-connection").first()).toBeVisible();
});

test("home and disclosure work with JavaScript disabled", async ({
  browser,
}) => {
  const context = await browser.newContext({ javaScriptEnabled: false });
  const page = await context.newPage();
  await page.goto("http://127.0.0.1:1421/");
  await expect(
    page.getByRole("heading", { name: "Welcome back." }),
  ).toBeVisible();
  await page
    .locator("summary")
    .filter({ hasText: "Hardware connections" })
    .click();
  await expect(page.getByLabel("Hardware connection status")).toBeVisible();
  await context.close();
});

test("the static server returns a proper missing-page response", async ({
  request,
}) => {
  expect((await request.get("/missing-page/")).status()).toBe(404);
});

test("Settings categories fill the screen and preserve navigation", async ({
  page,
}) => {
  for (const path of [
    "/settings/",
    "/settings/power/",
    "/settings/network/",
    "/settings/audio/",
    "/settings/system/",
    "/settings/developer/",
    "/settings/logs/",
    "/setup/",
  ]) {
    await page.goto(path);
    const nav = page.getByRole("navigation", { name: "Settings categories" });
    await expect(nav).toBeVisible();
    await expect(page.getByRole("navigation", { name: "Main" })).toBeHidden();
    await expect(nav.locator('[aria-current="page"]')).toHaveCount(1);
    await expect(
      page.getByRole("link", { name: "Back to Home" }),
    ).toBeVisible();
  }
  await page.getByRole("link", { name: "Back to Home" }).click();
  await expect(
    page
      .getByRole("navigation", { name: "Main" })
      .getByRole("link", { name: "Home", exact: true }),
  ).toHaveAttribute("aria-current", "page");
});

test("Kiosk Updates retains the Settings sidebar through navigation and reload", async ({
  page,
}) => {
  await page.setViewportSize({ width: 800, height: 480 });
  await page.goto("/settings/system/");
  await page
    .getByRole("link", { name: "Open Kiosk Update", exact: true })
    .click();
  await expect(page).toHaveURL(/\/setup\//);
  for (const reload of [false, true]) {
    if (reload) await page.reload();
    const nav = page.getByRole("navigation", { name: "Settings categories" });
    await expect(nav).toBeVisible();
    await expect(nav.getByRole("link", { name: /System/ })).toHaveAttribute(
      "aria-current",
      "page",
    );
    await expect(page.getByRole("navigation", { name: "Main" })).toBeHidden();
    await expect(
      page.getByRole("heading", { name: "Kiosk Setup & Updates" }),
    ).toBeVisible();
  }
  await page.screenshot({ path: "/tmp/kiosk-updates-sidebar.png" });
  await page.getByRole("link", { name: "Back to System" }).click();
  await expect(page).toHaveURL(/\/settings\/system\//);
});

test("home links to a ready update without requesting installation", async ({
  page,
}, testInfo) => {
  await page.setViewportSize({ width: 800, height: 480 });
  await page.addInitScript(() => {
    const jobs: string[] = [];
    Object.assign(window, {
      jobs,
      isTauri: true,
      updateState: "up_to_date",
      __TAURI_INTERNALS__: {
        invoke: async (command: string) => {
          if (command === "get_update_status")
            return {
              state: Reflect.get(window, "updateState"),
              configured: true,
              message: "Local update status",
              version: "1.2.3",
            };
          if (command === "station") throw Error("Robot offline");
          jobs.push(command);
          return {};
        },
      },
    });
  });
  await page.goto("/");
  const link = page.getByRole("link", { name: "Update ready" });
  await expect(link).toBeHidden();
  await page.evaluate(() => Reflect.set(window, "updateState", "ready"));
  await expect(link).toBeInViewport({ ratio: 1 });
  expect((await link.boundingBox())?.height).toBeGreaterThanOrEqual(44);
  await page.screenshot({ path: testInfo.outputPath("home-update.png") });
  await page.evaluate(() => Reflect.set(window, "updateState", "installed"));
  await expect(link).toBeHidden();
  await page.evaluate(() => Reflect.set(window, "updateState", "ready"));
  await link.click();
  await expect(page).toHaveURL(/\/setup\/$/);
  await expect(
    page.getByRole("button", { name: "Install and restart kiosk" }),
  ).toBeEnabled();
  expect(await page.evaluate(() => Reflect.get(window, "jobs"))).toEqual([]);
});

test("update panel handles a browser preview without calling a robot service", async ({
  page,
}) => {
  await page.goto("/setup/");
  await expect(page.getByRole("status")).toHaveText(
    "Update checks are available on your robot.",
  );
  await expect(
    page.getByRole("button", { name: "Check for updates" }),
  ).toBeDisabled();
});

test("a stable release can be installed without an administrator permit", async ({
  page,
}) => {
  await page.addInitScript(() => {
    const requests: string[] = [];
    Object.assign(window, {
      isTauri: true,
      requestedUpdates: requests,
      __TAURI_INTERNALS__: {
        invoke: async (command: string) => {
          if (command === "get_update_status")
            return {
              state: "ready",
              message: "An update is ready to install.",
              version: "0.1.1",
              current_version: "0.1.0",
              configured: true,
              maintenance_ready: false,
            };
          if (command === "station") throw Error("No runtime");
          requests.push(command);
        },
      },
    });
  });
  await page.goto("/setup/");
  await expect(page.getByText(/resume with motor actions off/)).toBeVisible();
  await page.getByRole("button", { name: "Install and restart kiosk" }).click();
  expect(
    await page.evaluate(() => Reflect.get(window, "requestedUpdates")),
  ).toEqual(["install_update"]);
});

test("a staged preview stays out of the customer install flow", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        invoke: async (command: string) => {
          if (command === "get_update_status")
            return {
              state: "ready",
              message: "Preview",
              version: "0.1.1-rc.1",
              configured: true,
              maintenance_ready: true,
            };
          throw Error("Unexpected request");
        },
      },
    }),
  );
  await page.goto("/setup/");
  await expect(
    page.getByRole("button", { name: "Install and restart kiosk" }),
  ).toBeDisabled();
  await expect(page.getByText(/Preview releases require/)).toBeVisible();
});

test("a hardware warning after restart links home to the installed update", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        invoke: async (command: string) => {
          if (command === "get_update_status")
            return {
              state: "installed",
              message: "The kiosk update is installed.",
              version: "0.1.1",
              configured: true,
              hardware_warning: "No fresh reading from left wrist camera.",
            };
          throw Error("Unexpected request");
        },
      },
    }),
  );
  await page.goto("/");
  await page.getByRole("link", { name: "Check hardware" }).click();
  await expect(
    page.getByRole("heading", { name: "Update installed" }),
  ).toBeVisible();
  await expect(
    page.getByRole("region", { name: "Update progress" }).getByRole("alert"),
  ).toContainText("left wrist camera");
});

test("development preview identifies itself and cannot request install or runtime jobs", async ({
  page,
}) => {
  await page.addInitScript(() => {
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        invoke: async (command: string) => {
          if (command === "get_update_status")
            return {
              state: "ready",
              message: "A release is available.",
              development: true,
              configured: true,
              maintenance_ready: true,
              version: "0.0.1-rc.9",
              current_version: "0.0.1-rc.8",
              runtime_target: { implementation: "native", version: "0.1.0", protocol_version: 3 },
            };
          throw Error("Dev preview must not request an update job.");
        },
      },
    });
  });
  await page.goto("/setup/");
  await expect(
    page.getByText(/Development preview uses the installed robot host/),
  ).toBeVisible();
  for (const name of [
    "Check for updates",
    "Install and restart kiosk",
    "Install / repair robot runtime",
  ]) {
    await expect(
      page.getByRole("button", { name, exact: true }),
    ).toBeDisabled();
  }
  await page.getByText("Recovery options", { exact: true }).click();
  await expect(
    page.getByRole("button", { name: "Reinstall current kiosk" }),
  ).toBeDisabled();
});

test("runtime progress keeps the stable check separate from the installed preview", async ({
  page,
}) => {
  await page.addInitScript(() => {
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        invoke: async (command: string) => {
          if (command !== "get_update_status") throw Error("No runtime");
          const staged = location.search === "?staged";
          return {
            state: "runtime_installed",
            source: "runtime",
            current_version: "0.0.1-rc.20",
            message: "Robot runtime installed.",
            configured: true,
            stable_check: { version: staged ? "0.1.1" : null, checked_at: 123 },
            ready_version: staged ? "0.1.1" : undefined,
          };
        },
      },
    });
  });
  await page.goto("/setup/");
  await expect(page.getByText("Latest stable", { exact: true })).toBeVisible();
  await expect(page.locator(".versions")).toContainText(
    "No stable release yet",
  );
  await expect(
    page.getByRole("button", { name: "Install and restart kiosk" }),
  ).toHaveCount(0);
  await page.goto("/setup/?staged");
  await expect(page.locator(".versions")).toContainText("v0.1.1");
  await expect(
    page.getByRole("button", { name: "Install and restart kiosk" }),
  ).toBeEnabled();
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
  await page.goto("/setup/");
  await page.getByRole("button", { name: "Install and restart kiosk" }).click();
  await expect(
    page.getByText("Your update request has been queued.", { exact: true }),
  ).toBeVisible();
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
              runtime_target: { implementation: "native", version: "0.1.0", protocol_version: 3 },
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
  await page.getByText("Recovery options", { exact: true }).click();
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
              runtime_target: { implementation: "native", version: "0.1.0", protocol_version: 3 },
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

for (const source of ["build", "download"] as const) {
  test(`${source} progress is visible and touch-friendly on the update screen`, async ({
    page,
  }, testInfo) => {
    await page.setViewportSize({ width: 800, height: 480 });
    await page.addInitScript(
      ({ source }) => {
        Object.assign(window, {
          isTauri: true,
          __TAURI_INTERNALS__: {
            invoke: async (command: string) => {
              if (command === "get_update_status")
                return {
                  state: source === "build" ? "building" : "downloading",
                  source,
                  message:
                    source === "build"
                      ? "Building the kiosk app from source."
                      : "Downloading the signed kiosk package.",
                  configured: true,
                  maintenance_ready: true,
                  version: "0.0.1-rc.7",
                  current_version: "0.0.1-rc.6",
                  runtime_enabled: true,
                  ...(source === "download"
                    ? { completed_bytes: 5242880, total_bytes: 10485760 }
                    : {}),
                };
              throw Error("No robot actions in this test");
            },
          },
        });
      },
      { source },
    );
    await page.goto("/setup/");
    await expect(
      page.getByRole("heading", {
        name:
          source === "build" ? "Building from source" : "Downloading release",
      }),
    ).toBeVisible();
    const progress = page.getByRole("progressbar");
    if (source === "download") {
      await expect(progress).toHaveAttribute("aria-valuenow", "50");
      await expect(page.getByText("5.0 MB of 10.0 MB")).toBeVisible();
    } else await expect(progress).not.toHaveAttribute("aria-valuenow");
    await expect(
      page.getByRole("button", { name: "Check for updates" }),
    ).toBeDisabled();
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    ).toBe(true);
    await page.screenshot({
      path: testInfo.outputPath(`${source}-progress.png`),
      fullPage: true,
    });
  });
}

test("an interrupted update reports the problem and keeps recovery accessible", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        invoke: async (command: string) => {
          if (command === "get_update_status")
            return {
              state: "interrupted",
              failed_stage: "building",
              source: "build",
              message: "The build process stopped before reporting completion.",
              configured: true,
              maintenance_ready: false,
            };
          throw Error("Unexpected command");
        },
      },
    }),
  );
  await page.goto("/setup/");
  await expect(
    page.getByRole("heading", { name: "Update interrupted" }),
  ).toBeVisible();
  await expect(page.getByRole("progressbar")).toHaveCount(0);
  await expect(
    page.getByRole("link", { name: "View update logs →" }),
  ).toBeVisible();
  await page.getByText("Recovery options", { exact: true }).click();
  await expect(
    page.getByRole("button", { name: "Reinstall current kiosk" }),
  ).toBeDisabled();
});

test("up-to-date checks do not pretend installation stages ran", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        invoke: async (command: string) => {
          if (command === "get_update_status")
            return {
              state: "up_to_date",
              message: "Your kiosk is up to date.",
              configured: true,
            };
          throw Error("Unexpected command");
        },
      },
    }),
  );
  await page.goto("/setup/");
  await expect(page.getByRole("heading", { name: "Up to date" })).toBeVisible();
  await expect(
    page.getByRole("list", { name: "Installation stages" }),
  ).toHaveCount(0);
});

test("a pending restart remains a pending stage", async ({ page }) => {
  await page.addInitScript(() =>
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        invoke: async (command: string) => {
          if (command === "get_update_status")
            return {
              state: "installed",
              message: "Restart the kiosk to finish.",
              restart_required: true,
              configured: true,
            };
          throw Error("Unexpected command");
        },
      },
    }),
  );
  await page.goto("/setup/");
  await expect(
    page.getByRole("heading", { name: "Restart to finish" }),
  ).toBeVisible();
  await expect(
    page.locator('.update-steps [aria-current="step"]'),
  ).toContainText("Restart");
});
