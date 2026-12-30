import { useMemo, useState } from "react";
import {
  ArrowSquareOut as ExternalLink,
  DownloadSimple as Download,
  Eye,
  FileCode as FileBinary,
} from "@phosphor-icons/react";
function formatSize(bytes: number): string {
  if (bytes === 0) return "0 B";
  const k = 1024;
  const sizes = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.floor(Math.log(bytes) / Math.log(k));
  return `${parseFloat((bytes / Math.pow(k, i)).toFixed(1))} ${sizes[i]}`;
}

export interface DetectedSignature {
  label: string;
  category: string;
}

const SIGNATURES: Array<{ offset?: number; bytes: number[]; label: string; category: string }> = [
  { bytes: [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], label: "PNG Image", category: "Image" },
  { bytes: [0xff, 0xd8, 0xff], label: "JPEG Image", category: "Image" },
  { bytes: [0x47, 0x49, 0x46, 0x38], label: "GIF Image", category: "Image" },
  { bytes: [0x25, 0x50, 0x44, 0x46], label: "PDF Document", category: "Document" },
  { bytes: [0x50, 0x4b, 0x03, 0x04], label: "ZIP / Office / OpenXML Container", category: "Archive" },
  { bytes: [0x50, 0x4b, 0x05, 0x06], label: "Empty ZIP Archive", category: "Archive" },
  { bytes: [0x52, 0x61, 0x72, 0x21, 0x1a, 0x07], label: "RAR Archive", category: "Archive" },
  { bytes: [0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c], label: "7-Zip Archive", category: "Archive" },
  { bytes: [0x1f, 0x8b], label: "GZIP Compressed Data", category: "Archive" },
  { bytes: [0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00], label: "XZ Compressed Data", category: "Archive" },
  { bytes: [0x42, 0x5a, 0x68], label: "BZIP2 Compressed Data", category: "Archive" },
  { offset: 257, bytes: [0x75, 0x73, 0x74, 0x61, 0x72], label: "POSIX TAR Archive", category: "Archive" },
  { bytes: [0x53, 0x51, 0x4c, 0x69, 0x74, 0x65, 0x20, 0x66, 0x6f, 0x72, 0x6d, 0x61, 0x74], label: "SQLite 3 Database", category: "Database" },
  { bytes: [0x7f, 0x45, 0x4c, 0x46], label: "ELF Executable / Shared Library", category: "Binary" },
  { bytes: [0x00, 0x61, 0x73, 0x6d], label: "WebAssembly Module", category: "Binary" },
  { bytes: [0x4d, 0x5a], label: "Windows PE Executable / DLL", category: "Binary" },
  { bytes: [0xcf, 0xfa, 0xed, 0xfe], label: "Mach-O 64-bit Binary (LE)", category: "Binary" },
  { bytes: [0xfe, 0xed, 0xfa, 0xcf], label: "Mach-O 64-bit Binary (BE)", category: "Binary" },
  { bytes: [0xca, 0xfe, 0xba, 0xbe], label: "Java Class / Universal Mach-O", category: "Binary" },
  { bytes: [0x1a, 0x45, 0xdf, 0xa3], label: "Matroska / WebM Media", category: "Media" },
  { bytes: [0x66, 0x4c, 0x61, 0x43], label: "FLAC Audio", category: "Audio" },
  { bytes: [0x4f, 0x67, 0x67, 0x53], label: "Ogg Container", category: "Media" },
  { bytes: [0x49, 0x44, 0x33], label: "MP3 Audio (ID3)", category: "Audio" },
  { bytes: [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1], label: "Legacy Microsoft Office (OLE2)", category: "Document" },
  { bytes: [0x78, 0x01, 0x73, 0x0d, 0x62, 0x62, 0x60], label: "Apple Disk Image (DMG)", category: "Disk Image" },
];

export function detectBinarySignature(bytes: Uint8Array): DetectedSignature | null {
  if (bytes.length === 0) return null;
  // ISO BMFF (`ftyp` at offset 4) covers MP4/MOV/HEIC/HEIF/AVIF/M4A.
  if (
    bytes.length >= 12 &&
    bytes[4] === 0x66 &&
    bytes[5] === 0x74 &&
    bytes[6] === 0x79 &&
    bytes[7] === 0x70
  ) {
    const brand = String.fromCharCode(bytes[8], bytes[9], bytes[10], bytes[11]).trim();
    return { label: `ISO BMFF Media (${brand || "ftyp"})`, category: "Media" };
  }
  for (const sig of SIGNATURES) {
    const start = sig.offset ?? 0;
    if (bytes.length < start + sig.bytes.length) continue;
    let matched = true;
    for (let i = 0; i < sig.bytes.length; i++) {
      if (bytes[start + i] !== sig.bytes[i]) {
        matched = false;
        break;
      }
    }
    if (matched) return { label: sig.label, category: sig.category };
  }
  return null;
}

const INITIAL_ROWS = 64; // 1 KiB rendered initially to keep DOM lightweight
const ROW_STEP = 256; // +4 KiB per click up to bytes.length (max 64 KiB)

interface HexBinaryViewerProps {
  fileName: string;
  mimeType: string;
  totalSize: number;
  bytes: Uint8Array;
  isDark: boolean;
  onQuickLook?: () => void;
  onOpenSystemApp: () => void;
  onDownload: () => void;
}

export default function HexBinaryViewer({
  fileName,
  mimeType,
  totalSize,
  bytes,
  isDark,
  onQuickLook,
  onOpenSystemApp,
  onDownload,
}: HexBinaryViewerProps) {
  const maxRows = Math.ceil(bytes.length / 16);
  const [visibleRows, setVisibleRows] = useState(() => Math.min(INITIAL_ROWS, maxRows));

  const signature = useMemo(() => detectBinarySignature(bytes), [bytes]);

  const rows = useMemo(() => {
    const count = Math.min(visibleRows, maxRows);
    const out: Array<{ offset: string; hex: string; ascii: string }> = [];
    for (let r = 0; r < count; r++) {
      const start = r * 16;
      const slice = bytes.subarray(start, Math.min(start + 16, bytes.length));
      const hexParts: string[] = [];
      let ascii = "";
      for (let i = 0; i < 16; i++) {
        if (i < slice.length) {
          const b = slice[i];
          hexParts.push(b.toString(16).padStart(2, "0"));
          ascii += b >= 0x20 && b <= 0x7e ? String.fromCharCode(b) : ".";
        } else {
          hexParts.push("  ");
          ascii += " ";
        }
      }
      out.push({
        offset: start.toString(16).padStart(8, "0"),
        hex: `${hexParts.slice(0, 8).join(" ")}  ${hexParts.slice(8).join(" ")}`,
        ascii,
      });
    }
    return out;
  }, [bytes, maxRows, visibleRows]);

  const surface = isDark ? "bg-[#0d0e11] border-white/[0.08]" : "bg-white border-slate-200";
  const headerBg = isDark ? "bg-[#14161a] border-white/[0.06]" : "bg-slate-50 border-slate-200";

  return (
    <div className="w-full h-full flex flex-col p-3 sm:p-5 overflow-hidden">
      <div className={`flex flex-col flex-1 min-h-0 rounded-2xl border shadow-xs overflow-hidden ${surface}`}>
        <div className={`flex flex-wrap items-center justify-between gap-3 px-4 py-3 border-b shrink-0 ${headerBg}`}>
          <div className="flex items-center gap-3 min-w-0">
            <div className="h-9 w-9 rounded-xl bg-primary/10 text-primary flex items-center justify-center shrink-0">
              <FileBinary weight="duotone" className="h-5 w-5" />
            </div>
            <div className="min-w-0">
              <div className="text-sm font-semibold truncate text-foreground">{fileName}</div>
              <div className="flex items-center gap-2 flex-wrap text-[11px] text-muted-foreground tabular-nums">
                <span className="font-mono px-1.5 py-0.5 rounded bg-muted text-foreground/80">
                  {signature?.label ?? (mimeType || "application/octet-stream")}
                </span>
                <span>{formatSize(totalSize)}</span>
                <span>·</span>
                <span>
                  Inspecting first {formatSize(bytes.length)}
                  {totalSize > bytes.length ? " (header prefix)" : ""}
                </span>
              </div>
            </div>
          </div>

          <div className="flex items-center gap-2 shrink-0">
            {onQuickLook && (
              <button
                type="button"
                onClick={onQuickLook}
                className="flex items-center gap-1.5 px-3.5 py-1.5 rounded-full text-xs font-semibold bg-primary/10 hover:bg-primary/20 text-primary transition-colors cursor-pointer"
              >
                <Eye weight="duotone" className="h-3.5 w-3.5" />
                Quick Look
              </button>
            )}
            <button
              type="button"
              onClick={onOpenSystemApp}
              className="flex items-center gap-1.5 px-3.5 py-1.5 rounded-full text-xs font-semibold bg-[#0b57d0] hover:bg-[#0842a0] text-white transition-colors cursor-pointer"
            >
              <ExternalLink weight="duotone" className="h-3.5 w-3.5" />
              Open
            </button>
            <button
              type="button"
              onClick={onDownload}
              className="flex items-center gap-1.5 px-3.5 py-1.5 rounded-full text-xs font-semibold bg-slate-200/80 hover:bg-slate-300/80 dark:bg-white/10 dark:hover:bg-white/15 text-foreground transition-colors cursor-pointer"
            >
              <Download weight="duotone" className="h-3.5 w-3.5" />
              Download
            </button>
          </div>
        </div>

        <div className="flex-1 min-h-0 overflow-auto font-mono text-[11.5px] leading-5 p-3 sm:p-4 select-text">
          <div className="min-w-[640px] space-y-px tabular-nums">
            <div className="flex gap-4 pb-1.5 mb-1.5 border-b border-border/60 text-[10.5px] uppercase tracking-wider text-muted-foreground select-none">
              <span className="w-[72px] shrink-0">Offset</span>
              <span className="w-[388px] shrink-0">Hex (00..0f)</span>
              <span>ASCII</span>
            </div>
            {rows.map((row) => (
              <div
                key={row.offset}
                className="flex gap-4 px-1 -mx-1 rounded hover:bg-muted/60"
              >
                <span className="w-[72px] shrink-0 text-muted-foreground">{row.offset}</span>
                <span className="w-[388px] shrink-0 text-foreground/90 whitespace-pre">
                  {row.hex}
                </span>
                <span className="text-primary/80 dark:text-sky-300/80 whitespace-pre">
                  {row.ascii}
                </span>
              </div>
            ))}
          </div>

          {visibleRows < maxRows && (
            <div className="pt-4 pb-2 flex justify-center">
              <button
                type="button"
                onClick={() => setVisibleRows((v) => Math.min(maxRows, v + ROW_STEP))}
                className="px-4 py-1.5 rounded-full text-xs font-sans font-semibold bg-muted hover:bg-muted/80 text-foreground cursor-pointer transition-colors"
              >
                Show more ({formatSize(Math.min(bytes.length, (visibleRows + ROW_STEP) * 16))} of {formatSize(bytes.length)})
              </button>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
