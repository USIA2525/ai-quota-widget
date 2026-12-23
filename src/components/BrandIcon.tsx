import React, { useId } from "react";

interface Props {
  providerId: string;
  size?: number;
}

export const BrandIcon: React.FC<Props> = ({ providerId, size = 15 }) => {
  const uid = useId().replace(/:/g, "");

  switch (providerId) {
    case "antigravity":
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" fill="none" aria-hidden="true">
          <path
            d="M5 19L10.8 5.8C11.3 4.7 12.7 4.7 13.2 5.8L19 19"
            stroke={`url(#ag-${uid})`}
            strokeWidth="2.5"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
          <path
            d="M8.5 14.5C10.5 12.8 13.5 12.8 15.5 14.5"
            stroke="#38BDF8"
            strokeWidth="2.1"
            strokeLinecap="round"
          />
          <defs>
            <linearGradient id={`ag-${uid}`} x1="5" y1="19" x2="19" y2="5">
              <stop stopColor="#2DD4BF" />
              <stop offset="0.5" stopColor="#60A5FA" />
              <stop offset="1" stopColor="#F59E0B" />
            </linearGradient>
          </defs>
        </svg>
      );
    case "gemini":
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" fill="none" aria-hidden="true">
          <path
            d="M12 2.5C13.1 7.9 16.1 10.9 21.5 12C16.1 13.1 13.1 16.1 12 21.5C10.9 16.1 7.9 13.1 2.5 12C7.9 10.9 10.9 7.9 12 2.5Z"
            fill={`url(#gm-${uid})`}
          />
          <defs>
            <linearGradient id={`gm-${uid}`} x1="3" y1="3" x2="21" y2="21">
              <stop stopColor="#34D399" />
              <stop offset="0.5" stopColor="#60A5FA" />
              <stop offset="1" stopColor="#818CF8" />
            </linearGradient>
          </defs>
        </svg>
      );
    case "muse":
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" fill="none" aria-hidden="true">
          <path
            d="M3.5 15.5L7 8.5L10.2 15L13.8 8.5L17 15L20.5 9.5"
            stroke={`url(#ms-${uid})`}
            strokeWidth="2.5"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
          <defs>
            <linearGradient id={`ms-${uid}`} x1="3" y1="8" x2="21" y2="16">
              <stop stopColor="#60A5FA" />
              <stop offset="1" stopColor="#C084FC" />
            </linearGradient>
          </defs>
        </svg>
      );
    default:
      return (
        <svg width={size} height={size} viewBox="0 0 24 24" fill="none" aria-hidden="true">
          <circle cx="12" cy="12" r="8" stroke="#94A3B8" strokeWidth="2" />
          <path d="M8.5 12H15.5M12 8.5V15.5" stroke="#94A3B8" strokeWidth="2" strokeLinecap="round" />
        </svg>
      );
  }
};
