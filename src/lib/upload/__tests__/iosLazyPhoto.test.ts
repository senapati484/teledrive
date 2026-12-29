import { beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
  invoke: vi.fn(),
  getPlatform: vi.fn(() => "ios"),
  isTauriRuntime: vi.fn(() => true),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: h.invoke,
}));

vi.mock("@/lib/platform", () => ({
  getPlatform: h.getPlatform,
}));

vi.mock("@/lib/runtime/bridge", () => ({
  isTauriRuntime: h.isTauriRuntime,
}));

import {
  isIosLazyPickerAvailable,
  isIosLazyUploadSource,
  pickIosPhotosLazy,
  prepareIosLazyPhoto,
  releaseIosLazyPhoto,
} from "../iosLazyPhoto";

describe("iosLazyPhoto", () => {
  beforeEach(() => {
    h.invoke.mockReset().mockResolvedValue(undefined);
    h.getPlatform.mockReturnValue("ios");
    h.isTauriRuntime.mockReturnValue(true);
  });

  it("reports availability strictly on Tauri iOS", () => {
    expect(isIosLazyPickerAvailable()).toBe(true);
    h.getPlatform.mockReturnValue("android");
    expect(isIosLazyPickerAvailable()).toBe(false);
    h.getPlatform.mockReturnValue("ios");
    h.isTauriRuntime.mockReturnValue(false);
    expect(isIosLazyPickerAvailable()).toBe(false);
  });

  it("returns lightweight placeholder handles (size: -1) immediately from PHPicker", async () => {
    h.invoke.mockResolvedValueOnce([
      { id: "uuid-1", name: "IMG_1024.HEIC", mime: "image/heic" },
      { id: "uuid-2", name: "CLIP_0001.MOV", mime: "video/quicktime" },
    ]);

    const picked = await pickIosPhotosLazy();
    expect(h.invoke).toHaveBeenCalledWith("ios_pick_photos_lazy");
    expect(picked).toEqual([
      { iosLazyId: "uuid-1", name: "IMG_1024.HEIC", size: -1, type: "image/heic" },
      { iosLazyId: "uuid-2", name: "CLIP_0001.MOV", size: -1, type: "video/quicktime" },
    ]);
    expect(isIosLazyUploadSource(picked[0])).toBe(true);
    expect(isIosLazyUploadSource({ androidLazyId: "a1" })).toBe(false);
  });

  it("stages lazily and releases cleanly", async () => {
    h.invoke.mockResolvedValueOnce({
      path: "/private/tmp/teledrive_lazy_picker/uuid-1/IMG_1024.HEIC",
      size: 4_123_456,
      name: "IMG_1024.HEIC",
      mime: "image/heic",
    });

    const prepared = await prepareIosLazyPhoto("uuid-1");
    expect(h.invoke).toHaveBeenCalledWith("ios_prepare_lazy_photo", { id: "uuid-1" });
    expect(prepared.size).toBe(4_123_456);

    releaseIosLazyPhoto("uuid-1");
    expect(h.invoke).toHaveBeenCalledWith("ios_release_lazy_photo", { id: "uuid-1" });
  });
});
