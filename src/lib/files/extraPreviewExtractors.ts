/**
 * Pure, DOM-independent parsers for everyday non-code file formats:
 *   - Email messages (`.eml`, RFC 5322 + MIME multipart)
 *   - Contact cards (`.vcf`, `.vcard`, vCard 3.0/4.0)
 *   - Calendar invites (`.ics`, `.ifb`, iCalendar RFC 5545)
 *   - Font MIME resolution (`.ttf`, `.otf`, `.woff`, `.woff2`)
 */

export interface EmailAttachmentSummary {
  filename: string;
  contentType: string;
}

export interface EmailPreviewData {
  kind: "email";
  subject: string;
  from: string;
  to: string;
  cc: string;
  date: string;
  textBody: string;
  htmlBody: string;
  attachments: EmailAttachmentSummary[];
}

export interface VCardEntry {
  fullName: string;
  organization: string;
  title: string;
  phones: string[];
  emails: string[];
  urls: string[];
  addresses: string[];
  birthday: string;
  note: string;
}

export interface VCardPreviewData {
  kind: "vcard";
  entries: VCardEntry[];
}

export interface CalendarEventEntry {
  summary: string;
  start: string;
  end: string;
  location: string;
  organizer: string;
  attendees: string[];
  status: string;
  description: string;
}

export interface CalendarPreviewData {
  kind: "calendar";
  calendarName: string;
  events: CalendarEventEntry[];
}

export interface FontPreviewData {
  kind: "font";
  fileName: string;
  mimeType: string;
  bytes: Uint8Array;
}

export type ExtraPreviewData =
  | EmailPreviewData
  | VCardPreviewData
  | CalendarPreviewData
  | FontPreviewData;

export function getFontMimeType(fileName: string): string {
  const ext = fileName.split(".").pop()?.toLowerCase() ?? "";
  switch (ext) {
    case "woff2":
      return "font/woff2";
    case "woff":
      return "font/woff";
    case "otf":
      return "font/otf";
    case "ttf":
    default:
      return "font/ttf";
  }
}

/** RFC 5322 / 5545 line unfolding (continuation lines start with space or tab). */
function unfoldLines(raw: string): string[] {
  const normalized = raw.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  const lines = normalized.split("\n");
  const unfolded: string[] = [];
  for (const line of lines) {
    if ((line.startsWith(" ") || line.startsWith("\t")) && unfolded.length > 0) {
      unfolded[unfolded.length - 1] += line.slice(1);
    } else {
      unfolded.push(line);
    }
  }
  return unfolded;
}

function unescapeVCardValue(val: string): string {
  return val
    .replace(/\\n/gi, "\n")
    .replace(/\\,/g, ",")
    .replace(/\\;/g, ";")
    .replace(/\\\\/g, "\\")
    .trim();
}

function formatIcsDate(raw: string): string {
  const clean = raw.trim();
  const m = clean.match(/^(\d{4})(\d{2})(\d{2})(?:T(\d{2})(\d{2})(\d{2})(Z)?)?$/);
  if (!m) return clean;
  const [, y, mo, d, hh, mm, ss, z] = m;
  if (!hh) return `${y}-${mo}-${d}`;
  const iso = `${y}-${mo}-${d}T${hh}:${mm}:${ss || "00"}${z || ""}`;
  const dt = new Date(iso);
  if (Number.isNaN(dt.getTime())) return iso;
  return dt.toLocaleString(undefined, {
    dateStyle: "medium",
    timeStyle: "short",
  });
}

function decodeQuotedPrintable(input: string): string {
  const joined = input.replace(/=\r?\n/g, "");
  const bytes: number[] = [];
  for (let i = 0; i < joined.length; i++) {
    if (joined[i] === "=" && /^[0-9A-Fa-f]{2}$/.test(joined.slice(i + 1, i + 3))) {
      bytes.push(parseInt(joined.slice(i + 1, i + 3), 16));
      i += 2;
    } else {
      bytes.push(joined.charCodeAt(i) & 0xff);
    }
  }
  try {
    return new TextDecoder("utf-8", { fatal: false }).decode(new Uint8Array(bytes));
  } catch {
    return joined;
  }
}

function decodeBase64Text(input: string): string {
  try {
    const cleaned = input.replace(/\s+/g, "");
    const bin = atob(cleaned);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    return new TextDecoder("utf-8", { fatal: false }).decode(bytes);
  } catch {
    return input;
  }
}

function decodeBody(rawBody: string, encoding: string): string {
  const enc = encoding.toLowerCase().trim();
  if (enc === "quoted-printable") return decodeQuotedPrintable(rawBody);
  if (enc === "base64") return decodeBase64Text(rawBody);
  return rawBody;
}

function parseHeaders(headerBlock: string): Record<string, string> {
  const headers: Record<string, string> = {};
  for (const line of unfoldLines(headerBlock)) {
    const idx = line.indexOf(":");
    if (idx <= 0) continue;
    const key = line.slice(0, idx).trim().toLowerCase();
    const val = line.slice(idx + 1).trim();
    headers[key] = headers[key] ? `${headers[key]}, ${val}` : val;
  }
  return headers;
}

function extractBoundary(contentType: string): string | null {
  const m = contentType.match(/boundary=(?:"([^"]+)"|([^;\s]+))/i);
  return m ? (m[1] ?? m[2]) : null;
}

function extractFilename(headerVal: string): string | null {
  const m = headerVal.match(/(?:filename|name)=(?:"([^"]+)"|([^;\s]+))/i);
  return m ? (m[1] ?? m[2]) : null;
}

export function parseEmailPreview(raw: string): EmailPreviewData {
  const normalized = raw.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  const splitIdx = normalized.indexOf("\n\n");
  const headerBlock = splitIdx >= 0 ? normalized.slice(0, splitIdx) : normalized;
  const bodyBlock = splitIdx >= 0 ? normalized.slice(splitIdx + 2) : "";
  const headers = parseHeaders(headerBlock);

  const attachments: EmailAttachmentSummary[] = [];
  let textBody = "";
  let htmlBody = "";

  const MAX_MIME_DEPTH = 16;
  const walkPart = (partHeaders: Record<string, string>, partBody: string, depth = 0) => {
    if (depth > MAX_MIME_DEPTH) return;
    const contentType = partHeaders["content-type"] || "text/plain";
    const disposition = partHeaders["content-disposition"] || "";
    const transferEncoding = partHeaders["content-transfer-encoding"] || "";
    const boundary = extractBoundary(contentType);

    if (boundary && contentType.toLowerCase().includes("multipart/")) {
      const marker = `--${boundary}`;
      const chunks = partBody.split(marker);
      for (let i = 1; i < chunks.length; i++) {
        const chunk = chunks[i];
        if (chunk.startsWith("--")) break;
        const trimmed = chunk.startsWith("\n") ? chunk.slice(1) : chunk;
        const pSplit = trimmed.indexOf("\n\n");
        if (pSplit < 0) continue;
        walkPart(parseHeaders(trimmed.slice(0, pSplit)), trimmed.slice(pSplit + 2), depth + 1);
      }
      return;
    }

    const fileName = extractFilename(disposition) || extractFilename(contentType);
    if (disposition.toLowerCase().includes("attachment") || (fileName && !contentType.toLowerCase().startsWith("text/"))) {
      attachments.push({
        filename: fileName || "attachment",
        contentType: contentType.split(";")[0].trim(),
      });
      return;
    }

    const decoded = decodeBody(partBody, transferEncoding).trim();
    const ctLower = contentType.toLowerCase();
    if (ctLower.includes("text/html") && !htmlBody) {
      htmlBody = decoded;
    } else if (ctLower.includes("text/plain") && !textBody) {
      textBody = decoded;
    } else if (!textBody && !htmlBody && decoded) {
      textBody = decoded;
    }
  };

  walkPart(headers, bodyBlock);

  return {
    kind: "email",
    subject: headers["subject"] || "(No subject)",
    from: headers["from"] || "",
    to: headers["to"] || "",
    cc: headers["cc"] || "",
    date: headers["date"] || "",
    textBody,
    htmlBody,
    attachments,
  };
}

export function parseVCardPreview(raw: string): VCardPreviewData {
  const lines = unfoldLines(raw);
  const entries: VCardEntry[] = [];
  let current: VCardEntry | null = null;

  for (const line of lines) {
    const upper = line.trim().toUpperCase();
    if (upper === "BEGIN:VCARD") {
      current = {
        fullName: "",
        organization: "",
        title: "",
        phones: [],
        emails: [],
        urls: [],
        addresses: [],
        birthday: "",
        note: "",
      };
      continue;
    }
    if (upper === "END:VCARD") {
      if (current) {
        if (!current.fullName) {
          current.fullName = current.emails[0] || current.phones[0] || "Unnamed contact";
        }
        entries.push(current);
        current = null;
      }
      continue;
    }
    if (!current) continue;

    const colonIdx = line.indexOf(":");
    if (colonIdx <= 0) continue;
    const propName = line.slice(0, colonIdx).split(";")[0].trim().toUpperCase();
    const rawVal = line.slice(colonIdx + 1);
    const val = unescapeVCardValue(rawVal);
    if (!val) continue;

    switch (propName) {
      case "FN":
        current.fullName = val;
        break;
      case "N":
        if (!current.fullName) {
          const parts = rawVal.split(";").map(unescapeVCardValue).filter(Boolean);
          if (parts.length >= 2) current.fullName = `${parts[1]} ${parts[0]}`.trim();
          else if (parts.length === 1) current.fullName = parts[0];
        }
        break;
      case "ORG":
        current.organization = rawVal.split(";").map(unescapeVCardValue).filter(Boolean).join(" · ");
        break;
      case "TITLE":
        current.title = val;
        break;
      case "TEL":
        current.phones.push(val);
        break;
      case "EMAIL":
        current.emails.push(val);
        break;
      case "URL":
        current.urls.push(val);
        break;
      case "ADR":
        current.addresses.push(rawVal.split(";").map(unescapeVCardValue).filter(Boolean).join(", "));
        break;
      case "BDAY":
        current.birthday = formatIcsDate(val);
        break;
      case "NOTE":
        current.note = val;
        break;
    }
  }

  return { kind: "vcard", entries };
}

export function parseIcsPreview(raw: string): CalendarPreviewData {
  const lines = unfoldLines(raw);
  const events: CalendarEventEntry[] = [];
  let calendarName = "";
  let current: CalendarEventEntry | null = null;

  for (const line of lines) {
    const upper = line.trim().toUpperCase();
    if (upper === "BEGIN:VEVENT") {
      current = {
        summary: "",
        start: "",
        end: "",
        location: "",
        organizer: "",
        attendees: [],
        status: "",
        description: "",
      };
      continue;
    }
    if (upper === "END:VEVENT") {
      if (current) {
        if (!current.summary) current.summary = "Untitled event";
        events.push(current);
        current = null;
      }
      continue;
    }

    const colonIdx = line.indexOf(":");
    if (colonIdx <= 0) continue;
    const propHead = line.slice(0, colonIdx);
    const propName = propHead.split(";")[0].trim().toUpperCase();
    const rawVal = line.slice(colonIdx + 1);
    const val = unescapeVCardValue(rawVal);

    if (!current) {
      if (propName === "X-WR-CALNAME" && val) calendarName = val;
      continue;
    }

    switch (propName) {
      case "SUMMARY":
        current.summary = val;
        break;
      case "DTSTART":
        current.start = formatIcsDate(rawVal);
        break;
      case "DTEND":
        current.end = formatIcsDate(rawVal);
        break;
      case "LOCATION":
        current.location = val;
        break;
      case "ORGANIZER": {
        const cnMatch = propHead.match(/CN=([^;]+)/i);
        current.organizer = cnMatch
          ? unescapeVCardValue(cnMatch[1].replace(/^"|"$/g, ""))
          : val.replace(/^mailto:/i, "");
        break;
      }
      case "ATTENDEE": {
        const cnMatch = propHead.match(/CN=([^;]+)/i);
        const label = cnMatch
          ? unescapeVCardValue(cnMatch[1].replace(/^"|"$/g, ""))
          : val.replace(/^mailto:/i, "");
        if (label) current.attendees.push(label);
        break;
      }
      case "STATUS":
        current.status = val;
        break;
      case "DESCRIPTION":
        current.description = val;
        break;
    }
  }

  return { kind: "calendar", calendarName, events };
}
