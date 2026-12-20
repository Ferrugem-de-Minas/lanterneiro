/** A lanterna do Lanterneiro: acesa quando o Claude está trabalhando. */
export function Lantern({ lit, size = 32 }: { lit: boolean; size?: number }) {
  return (
    <svg className={lit ? "lantern lit" : "lantern"} width={size} height={size} viewBox="0 0 64 64" aria-hidden>
      <path className="lantern-frame" d="M25 15v-4a7 7 0 0 1 14 0v4" fill="none" strokeWidth="4" strokeLinecap="round" />
      <path className="lantern-body" d="M17 15h30v5h-2c2 9 2 19-1 29h3v6H17v-6h3c-3-10-3-20-1-29h-2z" />
      <path className="lantern-glass" d="M24 21h16c2 9 2 18-1 27H25c-3-9-3-18-1-27z" />
      <path className="lantern-flame" d="M32 26c5 6 5 14 0 18-5-4-5-12 0-18z" />
    </svg>
  );
}
