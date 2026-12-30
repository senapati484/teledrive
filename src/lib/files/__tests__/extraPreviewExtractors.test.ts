import { describe, expect, it } from "vitest";
import {
  getFontMimeType,
  parseEmailPreview,
  parseIcsPreview,
  parseVCardPreview,
} from "../extraPreviewExtractors";

describe("extraPreviewExtractors", () => {
  it("resolves font MIME types accurately", () => {
    expect(getFontMimeType("Inter.woff2")).toBe("font/woff2");
    expect(getFontMimeType("OpenSans.woff")).toBe("font/woff");
    expect(getFontMimeType("Display.otf")).toBe("font/otf");
    expect(getFontMimeType("Mono.ttf")).toBe("font/ttf");
  });

  it("parses multipart .eml headers, plain body, HTML body, and attachments", () => {
    const raw = [
      "From: Alice <alice@example.com>",
      "To: Bob <bob@example.com>",
      "Subject: Project Update",
      "Date: Wed, 30 Dec 2026 10:00:00 +0530",
      'Content-Type: multipart/mixed; boundary="abc123"',
      "",
      "--abc123",
      "Content-Type: text/plain; charset=utf-8",
      "",
      "Hello from TeleDrive!",
      "--abc123",
      "Content-Type: text/html; charset=utf-8",
      "",
      "<p>Hello <strong>HTML</strong></p>",
      "--abc123",
      "Content-Type: application/pdf",
      'Content-Disposition: attachment; filename="report.pdf"',
      "",
      "JVBERi0xLjQK",
      "--abc123--",
    ].join("\r\n");

    const parsed = parseEmailPreview(raw);
    expect(parsed.subject).toBe("Project Update");
    expect(parsed.from).toContain("alice@example.com");
    expect(parsed.textBody).toBe("Hello from TeleDrive!");
    expect(parsed.htmlBody).toContain("<strong>HTML</strong>");
    expect(parsed.attachments).toEqual([
      { filename: "report.pdf", contentType: "application/pdf" },
    ]);
  });

  it("parses folded vCard contact entries", () => {
    const raw = [
      "BEGIN:VCARD",
      "VERSION:3.0",
      "FN:Sayan Senapati",
      "ORG:TeleDrive;Engineering",
      "TITLE:Developer",
      "TEL:+911234567890",
      "EMAIL:sayan@example.com",
      "ADR:;;123 Cloud St;Kolkata;WB;700001;India",
      "END:VCARD",
    ].join("\r\n");

    const parsed = parseVCardPreview(raw);
    expect(parsed.entries).toHaveLength(1);
    expect(parsed.entries[0].fullName).toBe("Sayan Senapati");
    expect(parsed.entries[0].organization).toBe("TeleDrive · Engineering");
    expect(parsed.entries[0].phones).toEqual(["+911234567890"]);
    expect(parsed.entries[0].emails).toEqual(["sayan@example.com"]);
  });

  it("parses iCalendar .ics events with organizer and attendees", () => {
    const raw = [
      "BEGIN:VCALENDAR",
      "X-WR-CALNAME:Team",
      "BEGIN:VEVENT",
      "SUMMARY:Release Review",
      "DTSTART:20261230T100000Z",
      "DTEND:20261230T110000Z",
      "LOCATION:Online Meet",
      "ORGANIZER;CN=Alice:mailto:alice@example.com",
      "ATTENDEE;CN=Bob:mailto:bob@example.com",
      "DESCRIPTION:Review v0.1.8 launch",
      "END:VEVENT",
      "END:VCALENDAR",
    ].join("\r\n");

    const parsed = parseIcsPreview(raw);
    expect(parsed.calendarName).toBe("Team");
    expect(parsed.events).toHaveLength(1);
    expect(parsed.events[0].summary).toBe("Release Review");
    expect(parsed.events[0].location).toBe("Online Meet");
    expect(parsed.events[0].organizer).toBe("Alice");
    expect(parsed.events[0].attendees).toEqual(["Bob"]);
  });
});
