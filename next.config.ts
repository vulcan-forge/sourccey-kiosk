import type { NextConfig } from "next";

const config: NextConfig = {
  allowedDevOrigins: process.env.SOURCCEY_DEV_TUNNEL_HOST
    ? [process.env.SOURCCEY_DEV_TUNNEL_HOST]
    : [],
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
