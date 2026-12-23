import React from "react";

export type UiIconName =
  | "grip"
  | "refresh"
  | "copy"
  | "check"
  | "ring"
  | "bar"
  | "compact"
  | "detail"
  | "lock"
  | "unlock"
  | "pin"
  | "pinoff"
  | "settings"
  | "close"
  | "globe"
  | "alert";

interface Props {
  name: UiIconName;
  size?: number;
}

export const UiIcon: React.FC<Props> = ({ name, size = 12 }) => {
  const common = {
    width: size,
    height: size,
    viewBox: "0 0 16 16",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.5,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    "aria-hidden": true,
  };

  switch (name) {
    case "grip":
      return (
        <svg {...common} fill="currentColor" stroke="none">
          <circle cx="5" cy="5.5" r="1.1" />
          <circle cx="8" cy="5.5" r="1.1" />
          <circle cx="11" cy="5.5" r="1.1" />
          <circle cx="5" cy="10.5" r="1.1" />
          <circle cx="8" cy="10.5" r="1.1" />
          <circle cx="11" cy="10.5" r="1.1" />
        </svg>
      );
    case "refresh":
      return (
        <svg {...common}>
          <path d="M13.2 8A5.2 5.2 0 1 1 11.7 4.3" />
          <path d="M13.2 2.8V5.6H10.4" />
        </svg>
      );
    case "copy":
      return (
        <svg {...common}>
          <rect x="5.5" y="5.5" width="7.5" height="8" rx="1.4" />
          <path d="M10.5 5.5V4A1.5 1.5 0 0 0 9 2.5H4A1.5 1.5 0 0 0 2.5 4V9A1.5 1.5 0 0 0 4 10.5H5.5" />
        </svg>
      );
    case "check":
      return (
        <svg {...common}>
          <path d="M3 8.5L6.4 11.8L13 4.5" />
        </svg>
      );
    case "ring":
      return (
        <svg {...common}>
          <circle cx="8" cy="8" r="5.2" opacity="0.35" />
          <path d="M8 2.8A5.2 5.2 0 1 1 3.3 10.2" />
        </svg>
      );
    case "bar":
      return (
        <svg {...common}>
          <path d="M2.5 5H13.5" />
          <path d="M2.5 8H10.5" />
          <path d="M2.5 11H12" />
        </svg>
      );
    case "compact":
      return (
        <svg {...common}>
          <path d="M3 6H13" />
          <path d="M3 10H13" />
        </svg>
      );
    case "detail":
      return (
        <svg {...common}>
          <rect x="2.5" y="3" width="11" height="4" rx="1" />
          <rect x="2.5" y="9" width="11" height="4" rx="1" />
        </svg>
      );
    case "lock":
      return (
        <svg {...common}>
          <rect x="3.5" y="7" width="9" height="6.5" rx="1.5" />
          <path d="M5.5 7V5.2A2.5 2.5 0 0 1 10.5 5.2V7" />
        </svg>
      );
    case "unlock":
      return (
        <svg {...common}>
          <rect x="3.5" y="7" width="9" height="6.5" rx="1.5" />
          <path d="M5.5 7V5.2A2.5 2.5 0 0 1 10.3 4.2" />
        </svg>
      );
    case "pin":
      return (
        <svg {...common}>
          <path d="M5.5 3H10.5L9.8 7.5L12 9.5H4L6.2 7.5L5.5 3Z" />
          <path d="M8 9.5V13.8" />
        </svg>
      );
    case "pinoff":
      return (
        <svg {...common}>
          <path d="M5.5 3H10.5L9.8 7.5L12 9.5H4L6.2 7.5L5.5 3Z" opacity="0.45" />
          <path d="M2.5 2.5L13.5 13.5" />
        </svg>
      );
    case "settings":
      return (
        <svg {...common}>
          <circle cx="8" cy="8" r="2.2" />
          <path d="M8 2.2V3.8M8 12.2V13.8M2.2 8H3.8M12.2 8H13.8M3.9 3.9L5 5M11 11L12.1 12.1M12.1 3.9L11 5M5 11L3.9 12.1" />
        </svg>
      );
    case "close":
      return (
        <svg {...common}>
          <path d="M4 4L12 12M12 4L4 12" />
        </svg>
      );
    case "globe":
      return (
        <svg {...common}>
          <circle cx="8" cy="8" r="5.5" />
          <path d="M2.8 8H13.2M8 2.5C9.6 4.1 10.2 6 10.2 8C10.2 10 9.6 11.9 8 13.5C6.4 11.9 5.8 10 5.8 8C5.8 6 6.4 4.1 8 2.5Z" />
        </svg>
      );
    case "alert":
      return (
        <svg {...common}>
          <circle cx="8" cy="8" r="5.5" />
          <path d="M8 5.2V8.4" />
          <circle cx="8" cy="10.8" r="0.6" fill="currentColor" stroke="none" />
        </svg>
      );
  }
};
