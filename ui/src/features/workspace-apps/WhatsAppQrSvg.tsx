import { qrSvgPath, type QrMatrix } from "../settings/qrCode";

export default function WhatsAppQrSvg({
  matrix,
  size,
  label,
}: {
  matrix: QrMatrix;
  size: number;
  label: string;
}) {
  return (
    <svg
      viewBox={`-4 -4 ${matrix.size + 8} ${matrix.size + 8}`}
      width={size}
      height={size}
      role="img"
      aria-label={label}
    >
      <rect
        x={-4}
        y={-4}
        width={matrix.size + 8}
        height={matrix.size + 8}
        fill="var(--color-qr-bg)"
      />
      <path d={qrSvgPath(matrix)} fill="var(--color-qr-fg)" />
    </svg>
  );
}
