import React, { useId } from "react";

interface BatonLogoProps {
  className?: string;
}

/**
 * Crisp inline vector brand emblem for Baton (matching the macOS B3 app icon:
 * electric-indigo brand tile + left vertical baton stem + right dual workflow
 * loops with agent nodes forming letter "B").
 */
export const BatonLogo: React.FC<BatonLogoProps> = ({
  className = "w-5 h-5",
}) => {
  const uid = useId().replace(/:/g, "");
  return (
    <svg
      viewBox="0 0 64 64"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      className={className}
      aria-hidden="true"
    >
      <defs>
        <linearGradient
          id={`${uid}-bg`}
          x1="8"
          y1="0"
          x2="56"
          y2="64"
          gradientUnits="userSpaceOnUse"
        >
          <stop offset="0%" stopColor="#5952f2" />
          <stop offset="55%" stopColor="#302ba3" />
          <stop offset="100%" stopColor="#1f1c6b" />
        </linearGradient>
        <linearGradient
          id={`${uid}-up`}
          x1="24"
          y1="30"
          x2="48"
          y2="12"
          gradientUnits="userSpaceOnUse"
        >
          <stop offset="0%" stopColor="#ffffff" stopOpacity="0.62" />
          <stop offset="100%" stopColor="#b8f5ff" />
        </linearGradient>
        <linearGradient
          id={`${uid}-low`}
          x1="24"
          y1="52"
          x2="50"
          y2="34"
          gradientUnits="userSpaceOnUse"
        >
          <stop offset="0%" stopColor="#ffffff" stopOpacity="0.54" />
          <stop offset="100%" stopColor="#ffffff" stopOpacity="0.98" />
        </linearGradient>
        <linearGradient
          id={`${uid}-grip`}
          x1="15"
          y1="40"
          x2="22"
          y2="53"
          gradientUnits="userSpaceOnUse"
        >
          <stop offset="0%" stopColor="#b8f0ff" />
          <stop offset="100%" stopColor="#ebf5ff" />
        </linearGradient>
        <mask id={`${uid}-nodes`}>
          <rect width="64" height="64" fill="white" />
          <circle cx="44.8" cy="21.4" r="4.6" fill="black" />
          <circle cx="47.8" cy="42.6" r="4.6" fill="black" />
        </mask>
      </defs>

      {/* Brand electric-indigo squircle tile */}
      <rect
        x="1"
        y="1"
        width="62"
        height="62"
        rx="15"
        fill={`url(#${uid}-bg)`}
        stroke="rgba(255,255,255,0.20)"
        strokeWidth="1.5"
      />

      {/* Right dual parallel workflow loops forming the upper & lower bowls of "B" */}
      <g mask={`url(#${uid}-nodes)`}>
        <path
          d="M25.5 13.6 H37.0 A7.8 7.8 0 0 1 37.0 29.2 H25.5"
          stroke={`url(#${uid}-up)`}
          strokeWidth="4.2"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
        <path
          d="M25.5 34.8 H40.0 A7.8 7.8 0 0 1 40.0 50.4 H25.5"
          stroke={`url(#${uid}-low)`}
          strokeWidth="4.2"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </g>

      {/* Two glowing agent workflow nodes */}
      <circle cx="44.8" cy="21.4" r="3.3" fill="#b8f5ff" />
      <circle cx="47.8" cy="42.6" r="3.3" fill="#ffffff" />

      {/* Left vertical Baton stem: sculpted grip + cyan collar + upward-tapering shaft */}
      <path
        d="M15.4 48.8 C15.4 45.4 16.4 43.2 16.5 41.2 A2.1 2.1 0 0 1 20.7 41.2 C20.8 43.2 21.8 45.4 21.8 48.8 A3.2 3.2 0 0 1 15.4 48.8 Z"
        fill={`url(#${uid}-grip)`}
      />
      <rect x="16.3" y="37.2" width="4.6" height="1.8" rx="0.9" fill="#9eeeff" />
      <path
        d="M16.6 35.3 L17.6 12.6 A1.0 1.0 0 0 1 19.6 12.6 L20.6 35.3 A2.0 2.0 0 0 1 16.6 35.3 Z"
        fill="#ffffff"
      />
    </svg>
  );
};
