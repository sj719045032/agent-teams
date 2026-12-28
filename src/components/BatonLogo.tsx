import React, { useId } from "react";

interface BatonLogoProps {
  className?: string;
}

/**
 * Crisp inline vector brand emblem for Baton (matching the macOS D3 app icon:
 * 3 parallel orchestration tracks with beat nodes + tapered minimalist baton).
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
          x1="12"
          y1="0"
          x2="54"
          y2="64"
          gradientUnits="userSpaceOnUse"
        >
          <stop offset="0%" stopColor="#1b1f33" />
          <stop offset="100%" stopColor="#090b14" />
        </linearGradient>
        <linearGradient
          id={`${uid}-t1`}
          x1="12"
          y1="20"
          x2="52"
          y2="20"
          gradientUnits="userSpaceOnUse"
        >
          <stop offset="0%" stopColor="#6175e6" stopOpacity="0.45" />
          <stop offset="100%" stopColor="#6bdcff" stopOpacity="0.95" />
        </linearGradient>
        <linearGradient
          id={`${uid}-t2`}
          x1="12"
          y1="32"
          x2="52"
          y2="32"
          gradientUnits="userSpaceOnUse"
        >
          <stop offset="0%" stopColor="#757af5" stopOpacity="0.5" />
          <stop offset="100%" stopColor="#c4d1ff" stopOpacity="0.95" />
        </linearGradient>
        <linearGradient
          id={`${uid}-t3`}
          x1="12"
          y1="44"
          x2="52"
          y2="44"
          gradientUnits="userSpaceOnUse"
        >
          <stop offset="0%" stopColor="#8a61f0" stopOpacity="0.45" />
          <stop offset="100%" stopColor="#bd94ff" stopOpacity="0.95" />
        </linearGradient>
        <linearGradient
          id={`${uid}-grip`}
          x1="14"
          y1="40"
          x2="25"
          y2="50"
          gradientUnits="userSpaceOnUse"
        >
          <stop offset="0%" stopColor="#8f9eff" />
          <stop offset="100%" stopColor="#4c53d4" />
        </linearGradient>
        <linearGradient
          id={`${uid}-shaft`}
          x1="24"
          y1="36"
          x2="50"
          y2="14"
          gradientUnits="userSpaceOnUse"
        >
          <stop offset="0%" stopColor="#e5ecff" />
          <stop offset="100%" stopColor="#ffffff" />
        </linearGradient>
        <mask id={`${uid}-cut`}>
          <rect width="64" height="64" fill="white" />
          <path
            d="M16 48 L49 15"
            stroke="black"
            strokeWidth="9.5"
            strokeLinecap="round"
          />
        </mask>
      </defs>

      {/* Squircle tile */}
      <rect
        x="1"
        y="1"
        width="62"
        height="62"
        rx="15"
        fill={`url(#${uid}-bg)`}
        stroke="rgba(255,255,255,0.16)"
        strokeWidth="1.5"
      />

      {/* 3 Orchestrated Tracks & Beat Nodes with true negative-space cutout */}
      <g mask={`url(#${uid}-cut)`}>
        <rect x="12" y="18.2" width="40" height="3.4" rx="1.7" fill={`url(#${uid}-t1)`} />
        <rect x="12" y="30.3" width="40" height="3.4" rx="1.7" fill={`url(#${uid}-t2)`} />
        <rect x="12" y="42.4" width="40" height="3.4" rx="1.7" fill={`url(#${uid}-t3)`} />

        {/* 3 staggered agent beat nodes */}
        <circle cx="21" cy="19.9" r="3.6" fill="#7be5ff" />
        <circle cx="44" cy="32.0" r="3.6" fill="#eef4ff" />
        <circle cx="37" cy="44.1" r="3.6" fill="#c09bff" />
      </g>

      {/* Refined minimalist Baton: anodized grip + cyan collar + tapered white shaft */}
      <g transform="translate(32 32) rotate(-42)">
        {/* Sculpted grip */}
        <path
          d="M-21 -3.2 C-17 -3.2 -14.2 -2.1 -11.5 -2.0 A2.0 2.0 0 0 1 -11.5 2.0 C-14.2 2.1 -17 3.2 -21 3.2 A3.2 3.2 0 0 1 -21 -3.2 Z"
          fill={`url(#${uid}-grip)`}
        />
        {/* Precision cyan-silver collar */}
        <rect x="-8.4" y="-2.2" width="1.9" height="4.4" rx="0.95" fill="#90e8ff" />
        {/* Tapered platinum shaft */}
        <path
          d="M-4.6 -1.9 L23.5 -0.85 A0.85 0.85 0 0 1 23.5 0.85 L-4.6 1.9 A1.9 1.9 0 0 1 -4.6 -1.9 Z"
          fill={`url(#${uid}-shaft)`}
        />
      </g>
    </svg>
  );
};
