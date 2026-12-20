import type { SVGProps } from "react";
const paths = {
  chat: "M3 4h18v12H9l-6 5Z",
  account: "M16 9a4 4 0 1 1-8 0 4 4 0 1 1 8 0M5 21a7 6 0 0 1 14 0",
  home: "m3 10 9-7 9 7v11h-6v-7H9v7H3Z",
  robot: "M4 8h16v13H4ZM12 3v5M9 13v2m6-2v2M8 18h8M1 12v6m22-6v6",
  settings:
    "M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8ZM12 2v3m0 14v3M2 12h3m14 0h3M5 5l2 2m10 10 2 2M5 19l2-2M17 7l2-2",
  battery: "M2 6h18v12H2ZM22 10v4M6 10v4m4-4v4m4-4v4",
  temperature: "M9 14V5a3 3 0 0 1 6 0v9a5 5 0 1 1-6 0ZM12 9v9",
  network:
    "M3 8a14 14 0 0 1 18 0M6 12a9 9 0 0 1 12 0M9 16a4 4 0 0 1 6 0M12 20h.01",
  ethernet: "M3 3h18v12H3ZM7 15v3h10v-3M12 18v4M6 7v4m4-4v4m4-4v4m4-4v4",
  chip: "M6 6h12v12H6ZM9 1v5m6-5v5M9 18v5m6-5v5M1 9h5m-5 6h5M18 9h5m-5 6h5",
  lidar: "M12 12h.01M8 8a6 6 0 0 1 8 0M4 4a12 12 0 0 1 16 0M12 12v9M6 21h12",
  camera: "M3 6h12v12H3ZM15 10l6-3v10l-6-3",
  cloud: "M6 18a5 5 0 0 1-1-10 7 7 0 0 1 13-1 5.5 5.5 0 0 1 0 11Z",
  check: "m5 12 4 4L19 6",
  close: "m6 6 12 12M6 18 18 6",
  refresh: "M20 8a9 9 0 1 0 1 8M20 2v6h-6",
  arrow: "m9 5 7 7-7 7",
  play: "m7 3 14 9-14 9Z",
  stop: "M5 5h14v14H5Z",
  tools: "m14 6 4-4a6 6 0 0 1-7 8L3 19l2 2 9-8a6 6 0 0 1 8-7l-4 4Z",
  logs: "M5 2h10l4 4v16H5ZM9 10h6m-6 4h6m-6 4h4",
  lock: "M5 10h14v12H5ZM8 10V6a4 4 0 0 1 8 0v4",
  microphone:
    "M9 5a3 3 0 0 1 6 0v7a3 3 0 0 1-6 0ZM5 10v2a7 7 0 0 0 14 0v-2M12 19v3M8 22h8",
  speaker: "M3 9h4l5-5v16l-5-5H3ZM16 8a6 6 0 0 1 0 8m3-11a10 10 0 0 1 0 14",
} as const;
export function Icon({
  name,
  ...props
}: SVGProps<SVGSVGElement> & { name: keyof typeof paths }) {
  return (
    <svg
      width="20"
      height="20"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      {...props}
    >
      <path d={paths[name]} />
    </svg>
  );
}
