import { defineConfig, devices } from "@playwright/test";
import config from "./playwright.config";

export default defineConfig({
  ...config,
  use: { ...config.use, launchOptions: {} },
  projects: [{ name: "webkit", use: { ...devices["Desktop Safari"] } }],
});
