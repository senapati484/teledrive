import { useEffect, useMemo, useRef, useState } from "react";
import { sanitizePreviewHtml } from "@/lib/files/sanitizeHtml";
import { runtimeOpenUrl } from "@/lib/runtime/bridge";
import {
  Buildings,
  CalendarBlank,
  Check,
  Copy,
  EnvelopeSimple,
  MapPin,
  Paperclip,
  Phone,
  TextAa,
  User,
  UsersThree,
} from "@phosphor-icons/react";
import { Input } from "@/components/ui/input";
import { cn } from "@/lib/utils";
import type {
  CalendarPreviewData,
  EmailPreviewData,
  FontPreviewData,
  VCardPreviewData,
} from "@/lib/files/extraPreviewExtractors";

const DEFAULT_SPECIMEN = "The quick brown fox jumps over the lazy dog";
const SPECIMEN_SIZES = [48, 36, 24, 18, 14, 12];

export function FontPreviewView({ data }: { data: FontPreviewData }) {
  const [sample, setSample] = useState(DEFAULT_SPECIMEN);
  const [loadedFamily, setLoadedFamily] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    const family = `TeleDrivePreviewFont_${Date.now()}`;
    const blob = new Blob([data.bytes as BlobPart], { type: data.mimeType });
    const url = URL.createObjectURL(blob);
    const face = new FontFace(family, `url("${url}")`);

    face
      .load()
      .then((loaded) => {
        if (!active) return;
        document.fonts.add(loaded);
        setLoadedFamily(family);
        setLoadError(null);
      })
      .catch((err) => {
        if (!active) return;
        setLoadError(err?.message || "Could not decode font file.");
      });

    return () => {
      active = false;
      document.fonts.delete(face);
      URL.revokeObjectURL(url);
    };
  }, [data]);

  return (
    <div className="w-full h-full overflow-y-auto p-4 sm:p-8 bg-background text-foreground">
      <div className="max-w-3xl mx-auto space-y-6">
        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3 rounded-2xl bg-card border border-border/80 p-4 sm:p-5">
          <div className="flex items-center gap-3 min-w-0">
            <div className="h-10 w-10 rounded-xl bg-accent/60 text-accent-foreground flex items-center justify-center shrink-0">
              <TextAa weight="duotone" className="h-5 w-5" />
            </div>
            <div className="min-w-0">
              <p className="text-sm font-semibold truncate">{data.fileName}</p>
              <p className="text-xs text-muted-foreground font-mono">{data.mimeType}</p>
            </div>
          </div>
          <Input
            value={sample}
            onChange={(e) => setSample(e.target.value)}
            placeholder="Type custom specimen text..."
            aria-label="Custom font specimen text"
            className="sm:max-w-xs h-9 rounded-full"
          />
        </div>

        {loadError ? (
          <div className="rounded-2xl bg-card border border-border/80 p-6 text-sm text-muted-foreground">
            {loadError}
          </div>
        ) : (
          <div className="rounded-2xl bg-card border border-border/80 p-5 sm:p-7 space-y-6">
            <div
              className="space-y-4 divide-y divide-border/60"
              style={loadedFamily ? { fontFamily: `"${loadedFamily}", sans-serif` } : undefined}
            >
              {SPECIMEN_SIZES.map((size) => (
                <div key={size} className="pt-4 first:pt-0 flex items-baseline gap-4">
                  <span className="w-10 text-[11px] font-mono text-muted-foreground tabular-nums shrink-0">
                    {size}px
                  </span>
                  <p
                    className="min-w-0 flex-1 break-words leading-snug text-foreground"
                    style={{ fontSize: `${size}px` }}
                  >
                    {sample || DEFAULT_SPECIMEN}
                  </p>
                </div>
              ))}
            </div>

            <div
              className="pt-5 border-t border-border/70 grid sm:grid-cols-2 gap-4 text-sm text-muted-foreground"
              style={loadedFamily ? { fontFamily: `"${loadedFamily}", sans-serif` } : undefined}
            >
              <p className="tracking-wide text-foreground break-words">
                ABCDEFGHIJKLMNOPQRSTUVWXYZ
              </p>
              <p className="tracking-wide text-foreground break-words">
                abcdefghijklmnopqrstuvwxyz
              </p>
              <p className="tracking-wide text-foreground sm:col-span-2 break-words">
                0123456789 · ! @ # $ % ^ &amp; * ( ) - _ + = ? /
              </p>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

export function EmailPreviewView({ data }: { data: EmailPreviewData }) {
  const [viewMode, setViewMode] = useState<"html" | "text">(
    data.htmlBody ? "html" : "text"
  );
  const safeHtml = useMemo(
    () =>
      data.htmlBody
        ? sanitizePreviewHtml(data.htmlBody)
        : "",
    [data.htmlBody]
  );

  return (
    <div className="w-full h-full overflow-y-auto p-4 sm:p-8 bg-background text-foreground">
      <div className="max-w-3xl mx-auto space-y-4">
        <div className="rounded-2xl bg-card border border-border/80 p-5 space-y-3">
          <div className="flex items-start justify-between gap-3">
            <h2 className="text-lg font-semibold tracking-tight text-foreground break-words">
              {data.subject}
            </h2>
            {data.htmlBody && data.textBody && (
              <div className="inline-flex items-center p-0.5 rounded-full bg-muted border border-border/70 shrink-0">
                {(["html", "text"] as const).map((m) => (
                  <button
                    key={m}
                    type="button"
                    onClick={() => setViewMode(m)}
                    className={cn(
                      "px-2.5 py-1 rounded-full text-[11px] font-medium cursor-pointer transition-colors",
                      viewMode === m
                        ? "bg-card text-foreground shadow-xs"
                        : "text-muted-foreground hover:text-foreground"
                    )}
                  >
                    {m === "html" ? "Rich" : "Plain"}
                  </button>
                ))}
              </div>
            )}
          </div>

          <dl className="grid grid-cols-[52px_1fr] gap-y-1.5 text-xs">
            {data.from && (
              <>
                <dt className="text-muted-foreground font-medium">From</dt>
                <dd className="text-foreground break-words select-text">{data.from}</dd>
              </>
            )}
            {data.to && (
              <>
                <dt className="text-muted-foreground font-medium">To</dt>
                <dd className="text-foreground break-words select-text">{data.to}</dd>
              </>
            )}
            {data.cc && (
              <>
                <dt className="text-muted-foreground font-medium">Cc</dt>
                <dd className="text-foreground break-words select-text">{data.cc}</dd>
              </>
            )}
            {data.date && (
              <>
                <dt className="text-muted-foreground font-medium">Date</dt>
                <dd className="text-muted-foreground tabular-nums">{data.date}</dd>
              </>
            )}
          </dl>

          {data.attachments.length > 0 && (
            <div className="pt-3 border-t border-border/60 flex flex-wrap gap-1.5">
              {data.attachments.map((att, idx) => (
                <span
                  key={`${att.filename}-${idx}`}
                  className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full bg-muted border border-border/70 text-[11px] font-medium text-foreground"
                >
                  <Paperclip weight="duotone" className="h-3.5 w-3.5 text-muted-foreground" />
                  <span className="truncate max-w-[200px]">{att.filename}</span>
                </span>
              ))}
            </div>
          )}
        </div>

        <div className="rounded-2xl bg-card border border-border/80 p-5 sm:p-6 select-text overflow-x-auto">
          {viewMode === "html" && safeHtml ? (
            <div
              className="prose prose-sm dark:prose-invert max-w-none break-words"
              onClick={(e) => {
                const anchor = (e.target as HTMLElement | null)?.closest("a[href]");
                if (!anchor) return;
                const href = anchor.getAttribute("href") || "";
                e.preventDefault();
                if (/^(?:https?|mailto|tel):/i.test(href.trim())) {
                  void runtimeOpenUrl(href).catch(() => {});
                }
              }}
              dangerouslySetInnerHTML={{ __html: safeHtml }}
            />
          ) : (
            <pre className="whitespace-pre-wrap break-words text-sm font-sans leading-relaxed text-foreground">
              {data.textBody || "(Empty message body)"}
            </pre>
          )}
        </div>
      </div>
    </div>
  );
}

export function VCardPreviewView({ data }: { data: VCardPreviewData }) {
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
    };
  }, []);

  const copyText = (key: string, value: string) => {
    void navigator.clipboard?.writeText(value).then(() => {
      setCopiedKey(key);
      if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
      copyTimerRef.current = setTimeout(() => {
        copyTimerRef.current = null;
        setCopiedKey(null);
      }, 1600);
    });
  };

  return (
    <div className="w-full h-full overflow-y-auto p-4 sm:p-8 bg-background text-foreground">
      <div className="max-w-xl mx-auto space-y-4">
        {data.entries.length === 0 ? (
          <div className="rounded-2xl bg-card border border-border/80 p-6 text-center text-sm text-muted-foreground">
            No contacts found in this vCard file.
          </div>
        ) : (
          data.entries.map((entry, idx) => (
            <div
              key={`${entry.fullName}-${idx}`}
              className="rounded-2xl bg-card border border-border/80 p-5 sm:p-6 space-y-4"
            >
              <div className="flex items-center gap-3.5">
                <div className="h-12 w-12 rounded-2xl bg-accent/70 text-accent-foreground flex items-center justify-center shrink-0">
                  <User weight="duotone" className="h-6 w-6" />
                </div>
                <div className="min-w-0">
                  <h2 className="text-base font-semibold text-foreground truncate">
                    {entry.fullName}
                  </h2>
                  {(entry.title || entry.organization) && (
                    <p className="text-xs text-muted-foreground flex items-center gap-1.5 truncate mt-0.5">
                      <Buildings weight="duotone" className="h-3.5 w-3.5 shrink-0" />
                      <span className="truncate">
                        {[entry.title, entry.organization].filter(Boolean).join(" · ")}
                      </span>
                    </p>
                  )}
                </div>
              </div>

              <div className="divide-y divide-border/60">
                {entry.phones.map((phone, i) => (
                  <div key={`tel-${i}`} className="py-2.5 flex items-center justify-between gap-3">
                    <span className="flex items-center gap-2.5 text-sm min-w-0 select-text">
                      <Phone weight="duotone" className="h-4 w-4 text-primary shrink-0" />
                      <span className="truncate tabular-nums">{phone}</span>
                    </span>
                    <button
                      type="button"
                      onClick={() => copyText(`tel-${idx}-${i}`, phone)}
                      aria-label={`Copy ${phone}`}
                      className="h-8 w-8 rounded-full flex items-center justify-center text-muted-foreground hover:text-foreground hover:bg-muted cursor-pointer shrink-0"
                    >
                      {copiedKey === `tel-${idx}-${i}` ? (
                        <Check weight="bold" className="h-3.5 w-3.5 text-emerald-500" />
                      ) : (
                        <Copy weight="duotone" className="h-3.5 w-3.5" />
                      )}
                    </button>
                  </div>
                ))}
                {entry.emails.map((email, i) => (
                  <div key={`mail-${i}`} className="py-2.5 flex items-center justify-between gap-3">
                    <span className="flex items-center gap-2.5 text-sm min-w-0 select-text">
                      <EnvelopeSimple weight="duotone" className="h-4 w-4 text-primary shrink-0" />
                      <span className="truncate">{email}</span>
                    </span>
                    <button
                      type="button"
                      onClick={() => copyText(`mail-${idx}-${i}`, email)}
                      aria-label={`Copy ${email}`}
                      className="h-8 w-8 rounded-full flex items-center justify-center text-muted-foreground hover:text-foreground hover:bg-muted cursor-pointer shrink-0"
                    >
                      {copiedKey === `mail-${idx}-${i}` ? (
                        <Check weight="bold" className="h-3.5 w-3.5 text-emerald-500" />
                      ) : (
                        <Copy weight="duotone" className="h-3.5 w-3.5" />
                      )}
                    </button>
                  </div>
                ))}
                {entry.addresses.map((addr, i) => (
                  <div key={`adr-${i}`} className="py-2.5 flex items-start gap-2.5 text-sm select-text">
                    <MapPin weight="duotone" className="h-4 w-4 text-muted-foreground shrink-0 mt-0.5" />
                    <span className="text-foreground">{addr}</span>
                  </div>
                ))}
              </div>

              {entry.note && (
                <p className="text-xs text-muted-foreground bg-muted/60 rounded-xl p-3 whitespace-pre-wrap select-text">
                  {entry.note}
                </p>
              )}
            </div>
          ))
        )}
      </div>
    </div>
  );
}

export function CalendarPreviewView({ data }: { data: CalendarPreviewData }) {
  return (
    <div className="w-full h-full overflow-y-auto p-4 sm:p-8 bg-background text-foreground">
      <div className="max-w-xl mx-auto space-y-4">
        {data.events.length === 0 ? (
          <div className="rounded-2xl bg-card border border-border/80 p-6 text-center text-sm text-muted-foreground">
            No calendar events found in this file.
          </div>
        ) : (
          data.events.map((evt, idx) => (
            <div
              key={`${evt.summary}-${idx}`}
              className="rounded-2xl bg-card border border-border/80 p-5 sm:p-6 space-y-4"
            >
              <div className="flex items-start gap-3.5">
                <div className="h-11 w-11 rounded-2xl bg-accent/70 text-accent-foreground flex items-center justify-center shrink-0">
                  <CalendarBlank weight="duotone" className="h-5.5 w-5.5" />
                </div>
                <div className="min-w-0 flex-1">
                  <h2 className="text-base font-semibold text-foreground break-words">
                    {evt.summary}
                  </h2>
                  {evt.start && (
                    <p className="text-xs text-muted-foreground tabular-nums mt-0.5">
                      {evt.start}
                      {evt.end ? ` – ${evt.end}` : ""}
                    </p>
                  )}
                </div>
              </div>

              <div className="space-y-2.5 text-sm">
                {evt.location && (
                  <div className="flex items-start gap-2.5 select-text">
                    <MapPin weight="duotone" className="h-4 w-4 text-primary shrink-0 mt-0.5" />
                    <span>{evt.location}</span>
                  </div>
                )}
                {(evt.organizer || evt.attendees.length > 0) && (
                  <div className="flex items-start gap-2.5 select-text">
                    <UsersThree weight="duotone" className="h-4 w-4 text-muted-foreground shrink-0 mt-0.5" />
                    <div className="space-y-1 text-xs">
                      {evt.organizer && (
                        <p className="text-foreground">
                          <span className="text-muted-foreground">Organizer: </span>
                          {evt.organizer}
                        </p>
                      )}
                      {evt.attendees.length > 0 && (
                        <p className="text-muted-foreground">
                          {evt.attendees.length} attendee{evt.attendees.length === 1 ? "" : "s"}:{" "}
                          <span className="text-foreground">{evt.attendees.join(", ")}</span>
                        </p>
                      )}
                    </div>
                  </div>
                )}
              </div>

              {evt.description && (
                <p className="text-xs text-muted-foreground bg-muted/60 rounded-xl p-3 whitespace-pre-wrap select-text leading-relaxed">
                  {evt.description}
                </p>
              )}
            </div>
          ))
        )}
      </div>
    </div>
  );
}
