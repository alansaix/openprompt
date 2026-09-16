// The Enhance mark for the notch: the OpenPrompt aperture with each blade
// filled solid, and a sparkle in its centre. Derived from the OpenPrompt mark
// but distinct from it, since OpenPrompt has its own cell. Drawn in currentColor.

const BLADES = [
  '16.50 62.27 24.15 43.37 27.38 35.40 48.33 35.40 58.17 42.79 63.10 46.50 20.82 76.20 18.32 68.16',
  '25.33 90.74 31.86 70.62 46.88 60.07 62.06 109.47 53.68 109.47 47.52 109.39 30.17 94.81',
  '55.16 79.82 59.57 79.89 106.60 80.64 101.91 94.45 77.31 109.79 60.64 97.68 56.97 85.72',
  '76.15 78.06 77.58 73.87 92.83 29.37 97.76 33.05 99.58 34.41 104.51 38.10 109.44 57.61 111.50 66.23 94.82 78.35',
  '39.81 26.62 51.72 18.21 71.83 19.63 80.64 20.26 87.08 40.06 81.06 57.61 77.42 54.88',
];

const SPARKLE =
  'M64.00 50.33C66.55 61.95 66.55 61.95 78.17 64.50C66.55 67.05 66.55 67.05 64.00 78.67C61.45 67.05 61.45 67.05 49.83 64.50C61.45 61.95 61.45 61.95 64.00 50.33Z';

export function EnhanceMark({ className }: { className?: string }) {
  return (
    <svg className={className} viewBox="14 17 100 95" fill="currentColor" aria-hidden>
      {BLADES.map(points => (
        <polygon key={points} points={points} />
      ))}
      <path d={SPARKLE} />
    </svg>
  );
}
