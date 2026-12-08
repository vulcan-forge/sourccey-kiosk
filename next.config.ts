import type { NextConfig } from "next";

const config: NextConfig = {
  output: "export",
  trailingSlash: true,
  poweredByHeader: false,
  reactStrictMode: true,
  images: { unoptimized: true },
  productionBrowserSourceMaps: false,
  // Keep type checking in-process; this environment drops child CLI stdout.
  experimental: { useTypeScriptCli: false },
};

export default config;
