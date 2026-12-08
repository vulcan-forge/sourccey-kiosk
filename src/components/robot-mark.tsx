export function RobotMark({ className }: { className?: string }) {
  return (
    <svg
      className={className}
      viewBox="0 0 48 48"
      fill="none"
      aria-hidden="true"
    >
      <path
        d="M24 4v7M20 4h8M12 16l-6 5v14l6 5M36 16l6 5v14l-6 5"
        stroke="currentColor"
        strokeWidth="2.5"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <rect
        x="12"
        y="11"
        width="24"
        height="30"
        rx="7"
        stroke="currentColor"
        strokeWidth="2.5"
      />
      <path
        d="M19 23v4M29 23v4M20 34h8"
        stroke="currentColor"
        strokeWidth="3"
        strokeLinecap="round"
      />
    </svg>
  );
}
