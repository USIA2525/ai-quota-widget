import React from "react";
import { GaugeStyle, UiScale } from "../types";

interface Props {
  pct: number;
  color: string;
  styleMode: GaugeStyle;
  uiScale?: UiScale;
}

export const Gauge: React.FC<Props> = ({
  pct,
  color,
  styleMode,
  uiScale = "standard",
}) => {
  const clamped = Math.max(0, Math.min(100, pct));

  if (styleMode === "bar") {
    return (
      <span className="mini-bar-track" aria-hidden="true">
        <span
          className="mini-bar-fill"
          style={{
            width: `${clamped}%`,
            backgroundColor: color,
          }}
        />
      </span>
    );
  }

  const size = uiScale === "compact" ? 16 : uiScale === "large" ? 20 : 18;
  const strokeWidth = uiScale === "compact" ? 2.3 : uiScale === "large" ? 2.8 : 2.5;
  const radius = (size - strokeWidth) / 2;
  const circumference = 2 * Math.PI * radius;
  const dashOffset = circumference * (1 - clamped / 100);

  return (
    <svg
      width={size}
      height={size}
      viewBox={`0 0 ${size} ${size}`}
      className="mini-ring-svg"
      aria-hidden="true"
    >
      <circle
        className="mini-ring-track"
        cx={size / 2}
        cy={size / 2}
        r={radius}
        fill="none"
        strokeWidth={strokeWidth}
      />
      <circle
        className="mini-ring-arc"
        cx={size / 2}
        cy={size / 2}
        r={radius}
        fill="none"
        stroke={color}
        strokeWidth={strokeWidth}
        strokeLinecap="round"
        strokeDasharray={circumference}
        strokeDashoffset={dashOffset}
        transform={`rotate(-90 ${size / 2} ${size / 2})`}
      />
    </svg>
  );
};
