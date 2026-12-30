import { describe, expect, it } from "vitest";
import { detectBinarySignature } from "../HexBinaryViewer";

describe("detectBinarySignature", () => {
  it("recognizes common binary, archive, database, and media magic headers", () => {
    expect(
      detectBinarySignature(new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))?.label
    ).toBe("PNG Image");
    expect(
      detectBinarySignature(new Uint8Array([0x52, 0x61, 0x72, 0x21, 0x1a, 0x07, 0x01]))?.label
    ).toBe("RAR Archive");
    expect(
      detectBinarySignature(new Uint8Array([0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c]))?.label
    ).toBe("7-Zip Archive");
    expect(
      detectBinarySignature(new Uint8Array([0x00, 0x61, 0x73, 0x6d, 0x01, 0x00]))?.label
    ).toBe("WebAssembly Module");
    expect(
      detectBinarySignature(new Uint8Array([0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0x00]))?.label
    ).toBe("Mach-O 64-bit Binary (LE)");
    expect(
      detectBinarySignature(new Uint8Array([0x4d, 0x5a, 0x90, 0x00]))?.label
    ).toBe("Windows PE Executable / DLL");
  });

  it("recognizes ISO BMFF ftyp headers and POSIX TAR at offset 257", () => {
    const heic = new Uint8Array(12);
    heic.set([0x00, 0x00, 0x00, 0x18, 0x66, 0x74, 0x79, 0x70, 0x68, 0x65, 0x69, 0x63]);
    expect(detectBinarySignature(heic)?.label).toBe("ISO BMFF Media (heic)");

    const tar = new Uint8Array(265);
    tar.set([0x75, 0x73, 0x74, 0x61, 0x72], 257);
    expect(detectBinarySignature(tar)?.label).toBe("POSIX TAR Archive");
  });

  it("returns null for empty or unknown payloads", () => {
    expect(detectBinarySignature(new Uint8Array(0))).toBeNull();
    expect(detectBinarySignature(new Uint8Array([0xde, 0xad, 0xbe, 0xef]))).toBeNull();
  });
});
