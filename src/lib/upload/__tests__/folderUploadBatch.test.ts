import { beforeEach, describe, expect, it, vi } from "vitest";
import { useAuthStore } from "@/stores/authStore";
import { useFileStore } from "@/stores/fileStore";

const h = vi.hoisted(() => ({
  invoke: vi.fn(),
  getSecret: vi.fn(async () => "-100123456"),
  toastError: vi.fn(),
  toastWarning: vi.fn(),
  toastInfo: vi.fn(),
  toastLoading: vi.fn(() => "toast-id"),
  toastDismiss: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: h.invoke,
}));

vi.mock("@/lib/secure/vault", () => ({
  VAULT_KEY_CHANNEL_ID: "teledrive_channel_id",
  channelIdKey: (phone: string) => `teledrive_channel_id:${phone}`,
  getSecret: h.getSecret,
}));

vi.mock("sonner", () => ({
  toast: {
    error: h.toastError,
    warning: h.toastWarning,
    info: h.toastInfo,
    loading: h.toastLoading,
    dismiss: h.toastDismiss,
    success: vi.fn(),
  },
}));

import {
  addFilesToUploadQueue,
  enqueueNativePathsForUpload,
  retryAllFailedUploads,
} from "../uploadManager";

describe("folder upload & native drop batch queue", () => {
  beforeEach(() => {
    h.invoke.mockReset();
    h.toastError.mockClear();
    h.toastWarning.mockClear();
    h.toastInfo.mockClear();
    useAuthStore.setState({
      isAuthenticated: true,
      phoneNumber: "+911234567890",
    });
    useFileStore.setState({
      files: [],
      currentFolder: "/Work",
      uploadQueue: [],
      bootstrapComplete: false,
      indexLoadState: "loading",
    });
  });

  it("collects native dropped CJK folder hierarchies, creates empty subfolders, and queues path uploads", async () => {
    h.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "collect_upload_paths") {
        return {
          files: [
            {
              abs_path: "C:\\Data\\日本語フォルダ\\中文目录\\レポート.pdf",
              name: "レポート.pdf",
              size: 2048,
              relative_path: "日本語フォルダ/中文目录/レポート.pdf",
            },
            {
              abs_path: "C:\\Data\\日本語フォルダ\\empty_marker.txt",
              name: "empty_marker.txt",
              size: 0,
              relative_path: "日本語フォルダ/empty_marker.txt",
            },
            {
              abs_path: "C:\\Data\\single.png",
              name: "single.png",
              size: 512,
              relative_path: null,
            },
          ],
          empty_folder_paths: ["/日本語フォルダ/空サブ"],
          skipped_errors: [],
          truncated: false,
        };
      }
      return null;
    });

    await enqueueNativePathsForUpload(["C:\\Data\\日本語フォルダ", "C:\\Data\\single.png"]);

    const { files, uploadQueue } = useFileStore.getState();

    // Empty subfolder tree created relative to current folder ("/Work")
    const folderNames = files
      .filter((f) => f.mime === "inode/directory")
      .map((f) => `${f.folderPath === "/" ? "" : f.folderPath}/${f.name}`);
    expect(folderNames).toContain("/Work");
    expect(folderNames).toContain("/Work/日本語フォルダ");
    expect(folderNames).toContain("/Work/日本語フォルダ/空サブ");

    // Non-empty files queued with preserved relative destinations and native disk paths
    expect(uploadQueue).toHaveLength(2);
    expect(uploadQueue[0]).toMatchObject({
      name: "レポート.pdf",
      size: 2048,
      folderPath: "/Work/日本語フォルダ/中文目录",
      status: "pending",
    });
    expect(uploadQueue[1]).toMatchObject({
      name: "single.png",
      size: 512,
      folderPath: "/Work",
      status: "pending",
    });

    // Single 0-byte file showed error toast without blocking valid files
    expect(h.toastError).toHaveBeenCalledTimes(1);
  });

  it("summarizes multiple 0-byte skipped files into a single toast and retries failed batch items", () => {
    const emptyA = new File([], "a.keep");
    const emptyB = new File([], "b.keep");
    const valid = new File(["ok"], "ok.txt");

    addFilesToUploadQueue([emptyA, emptyB, valid]);

    expect(h.toastError).toHaveBeenCalledTimes(1);
    const { uploadQueue } = useFileStore.getState();
    expect(uploadQueue).toHaveLength(1);

    useFileStore.setState({
      uploadQueue: [
        { id: "1", name: "one.bin", size: 100, progress: 40, status: "error", error: "network" },
        { id: "2", name: "two.bin", size: 200, progress: 100, status: "done" },
        { id: "3", name: "three.bin", size: 300, progress: 10, status: "error", error: "timeout" },
      ],
    });

    const retriedCount = retryAllFailedUploads();
    expect(retriedCount).toBe(2);

    const updated = useFileStore.getState().uploadQueue;
    expect(updated.find((i) => i.id === "1")?.status).toBe("pending");
    expect(updated.find((i) => i.id === "1")?.progress).toBe(0);
    expect(updated.find((i) => i.id === "2")?.status).toBe("done");
    expect(updated.find((i) => i.id === "3")?.status).toBe("pending");
  });
});
