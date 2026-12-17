// A perspective field of sampled curves. Dash spacing keeps the dots uniform along each ridge.
export function ActivityArt() {
  return (
    <svg className="activity-art" viewBox="0 0 520 420" aria-hidden fill="none">
      {Array.from({ length: 56 }, (_, i) => {
        const t = i / 55;
        const y = 180 + t * 210;
        const ridge = 155 + t * 210;
        const height = 65 + 173 * Math.sin(Math.PI * t);
        const drift = 55 * Math.sin(t * 6);
        return (
          <path key={i}
            d={`M-30 ${y + drift}
              C65 ${y + drift} ${ridge - 145} ${y + 60} ${ridge - 85} ${y - 32}
              S${ridge - 35} ${y - height} ${ridge} ${y - height}
              C${ridge + 60} ${y - height} ${ridge + 38} ${y - 10} ${ridge + 112} ${y - 56}
              S510 ${y - 150 - drift} 565 ${y - 128}`}
            stroke="currentColor" strokeWidth={1.4 + t * 1.2}
            strokeDasharray="0.1 5.2" strokeLinecap="round"
            opacity={0.2 + Math.sin(t * Math.PI) * 0.8}
          />
        );
      })}
    </svg>
  );
}
