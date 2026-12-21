// The SVG file the Import and export panel reads: as a drawing app would write it,
// with styles, gradients, a clip, a mask, `use` and turned text, and one thing the
// scene can't show (a blur filter), which the panel names.

export const POSTCARD = `<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 320 220" width="320" height="220">
  <title>Postcard</title>
  <style>
    .near { fill: #14532d } .far { fill: #3f7d58; opacity: .85 }
    #name { font-family: "Space Grotesk"; font-weight: 700; fill: #fff7ed }
  </style>
  <defs>
    <linearGradient id="sky" x2="0" y2="1">
      <stop stop-color="#1e3a8a"/><stop offset=".55" stop-color="#f97316"/><stop offset="1" stop-color="#fde68a"/>
    </linearGradient>
    <radialGradient id="sun"><stop offset=".55" stop-color="#fffbeb"/><stop offset="1" stop-color="#fbbf24" stop-opacity="0"/></radialGradient>
    <linearGradient id="fade" x2="0" y2="1"><stop stop-color="white" stop-opacity=".7"/><stop offset="1" stop-color="white" stop-opacity="0"/></linearGradient>
    <clipPath id="card"><rect width="320" height="220" rx="18"/></clipPath>
    <mask id="shine"><rect y="160" width="320" height="60" fill="url(#fade)"/></mask>
    <filter id="soft"><feGaussianBlur stdDeviation="2"/></filter>
    <g id="tree"><path d="M0 0L9 22H4L12 38H2V46H-2V38H-12L-4 22H-9Z"/></g>
  </defs>
  <g clip-path="url(#card)">
    <rect width="320" height="220" fill="url(#sky)"/>
    <circle cx="212" cy="104" r="46" fill="url(#sun)"/>
    <path class="far" d="M0 150Q40 96 84 132T170 118T262 126T320 104V220H0Z"/>
    <path class="near" d="M0 172c60-34 110-6 160-10s110-26 160-4v62H0z"/>
    <g fill="#052e16">
      <use xlink:href="#tree" transform="translate(44 126) scale(1.1)"/>
      <use xlink:href="#tree" x="78" y="130"/>
      <use xlink:href="#tree" transform="translate(276 122) scale(1.25)"/>
    </g>
    <path d="M0 186q20-8 40 0t40 0t40 0t40 0t40 0t40 0t40 0t40 0V220H0z" fill="#0c4a6e"/>
    <rect y="160" width="320" height="60" fill="#fde68a" mask="url(#shine)" filter="url(#soft)"/>
    <path d="M150 60q9-11 18 0q9-11 18 0M182 44q7-9 14 0q7-9 14 0" fill="none" stroke="#0f172a" stroke-width="2.4" stroke-linecap="round"/>
  </g>
  <text id="name" x="18" y="40" font-size="26">Lake Merritt</text>
  <text transform="translate(302 38) rotate(6)" text-anchor="end" font-size="13" font-style="italic" fill="#fff7ed">wish you were here</text>
  <rect x="1.5" y="1.5" width="317" height="217" rx="17" fill="none" stroke="#fff7ed" stroke-width="3" stroke-dasharray="1 6" stroke-linecap="round"/>
</svg>`;
