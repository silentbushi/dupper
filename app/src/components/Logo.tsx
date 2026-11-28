export function Logo({ size = 24 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true">
      <rect x="2" y="7" width="14" height="14" rx="3.5" fill="#2DD4BF" opacity="0.35" />
      <rect x="8" y="3" width="14" height="14" rx="3.5" fill="#2DD4BF" />
    </svg>
  );
}
