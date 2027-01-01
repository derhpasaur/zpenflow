// Inline icons so we don't pull in @fluentui/react-icons.

export const Svg = ({ size = 18, children, ...rest }) => (
    <svg
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.6"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
        {...rest}
    >
        {children}
    </svg>
);

export const TabletIcon = (p) => (
    <Svg {...p}>
        <rect x="5" y="3" width="14" height="18" rx="2" />
        <path d="M11 18h2" />
    </Svg>
);

export const MonitorIcon = (p) => (
    <Svg {...p}>
        <rect x="3" y="4" width="18" height="12" rx="2" />
        <path d="M8 20h8M12 16v4" />
    </Svg>
);

export const PenIcon = (p) => (
    <Svg {...p}>
        <path d="M4 20l4-1 11-11-3-3L5 16z" />
        <path d="M14 6l3 3" />
    </Svg>
);

export const MacroIcon = (p) => (
    <Svg {...p}>
        <path d="M4 6h11M4 12h8M4 18h11" />
        <path d="M16 9l4 3-4 3V9z" />
    </Svg>
);

export const SlidersIcon = (p) => (
    <Svg {...p}>
        <path d="M4 6h10M18 6h2M4 12h4M12 12h8M4 18h12" />
        <circle cx="16" cy="6" r="2" />
        <circle cx="10" cy="12" r="2" />
        <circle cx="18" cy="18" r="2" />
    </Svg>
);

export const ReconnectIcon = (p) => (
    <Svg size={16} strokeWidth="1.8" {...p}>
        <path d="M20 11a8 8 0 1 0-2.3 5.7" />
        <path d="M20 5v6h-6" />
    </Svg>
);

export const CheckIcon = ({ size = 14, stroke = "var(--pf-check-fg)", strokeWidth = "2.2" }) => (
    <Svg size={size} strokeWidth={strokeWidth} stroke={stroke}>
        <path d="M5 12l5 5 9-10" />
    </Svg>
);

export const DismissIcon = ({ size = 12 }) => (
    <Svg size={size} strokeWidth="2">
        <path d="M6 6l12 12M18 6L6 18" />
    </Svg>
);

export const InfoGlyph = () => (
    <svg width="10" height="10" viewBox="0 0 12 12" fill="none" aria-hidden="true">
        <circle cx="6" cy="3.1" r="0.95" fill="currentColor" />
        <rect x="5.2" y="5.2" width="1.6" height="4.2" rx="0.8" fill="currentColor" />
    </svg>
);

export const SearchIcon = ({ size = 14 }) => (
    <Svg size={size} strokeWidth="1.8">
        <circle cx="11" cy="11" r="6.5" />
        <path d="M16 16l4.5 4.5" />
    </Svg>
);
