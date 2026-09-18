// The Enhance mark: a draft line pulled through a focusing facet into a
// longer, cleaner line. It has to read as "improve this prompt" in the notch
// cell, so it is neither the OpenPrompt aperture (that has its own ring) nor
// the usual sparkle.

export function EnhanceMark({ className }: { className?: string }) {
  return (
    <svg className={className} viewBox="0 0 24 24" fill="currentColor" aria-hidden>
      <rect x="3" y="3.4" width="18" height="2.8" rx="1.4" />
      <path d="M12 7.6L17.4 12.4 12 17.2 6.6 12.4Z" />
      <rect x="6.2" y="17.8" width="11.6" height="2.8" rx="1.4" />
    </svg>
  );
}
