import { create } from "zustand";
import { persist } from "zustand/middleware";

/** Multi-device sync poll interval in milliseconds (0 = Manual only). */
export type SyncIntervalMs = 0 | 15000 | 30000 | 60000 | 300000;

/** Upload parallelism preset balancing throughput against Telegram rate limits. */
export type UploadConcurrencyMode = "conservative" | "balanced" | "fast";

/** Trash presentation style: hierarchical tree (default) or flat grid/list. */
export type TrashViewMode = "tree" | "flat";

interface UIState {
  viewMode: "grid" | "list";
  trashViewMode: TrashViewMode;
  theme: "light" | "dark" | "system";
  sidebarOpen: boolean;
  sortBy: string;
  filterType: string;
  syncIntervalMs: SyncIntervalMs;
  syncTelegramUploads: boolean;
  uploadConcurrencyMode: UploadConcurrencyMode;
  setViewMode: (viewMode: "grid" | "list") => void;
  setTrashViewMode: (trashViewMode: TrashViewMode) => void;
  setTheme: (theme: "light" | "dark" | "system") => void;
  toggleSidebar: () => void;
  setSidebarOpen: (open: boolean) => void;
  setSortBy: (sortBy: string) => void;
  setFilterType: (filterType: string) => void;
  setSyncIntervalMs: (syncIntervalMs: SyncIntervalMs) => void;
  setSyncTelegramUploads: (syncTelegramUploads: boolean) => void;
  setUploadConcurrencyMode: (uploadConcurrencyMode: UploadConcurrencyMode) => void;
}

export const useUIStore = create<UIState>()(
  persist(
    (set) => ({
      viewMode: "grid",
      trashViewMode: "tree",
      theme: "system",
      sidebarOpen: false,
      sortBy: "name_asc",
      filterType: "All",
      syncIntervalMs: 30000,
      syncTelegramUploads: true,
      uploadConcurrencyMode: "balanced",
      setViewMode: (viewMode) => set({ viewMode }),
      setTrashViewMode: (trashViewMode) => set({ trashViewMode }),
      setTheme: (theme) => set({ theme }),
      toggleSidebar: () => set((state) => ({ sidebarOpen: !state.sidebarOpen })),
      setSidebarOpen: (sidebarOpen) => set({ sidebarOpen }),
      setSortBy: (sortBy) => set({ sortBy }),
      setFilterType: (filterType) => set({ filterType }),
      setSyncIntervalMs: (syncIntervalMs) => set({ syncIntervalMs }),
      setSyncTelegramUploads: (syncTelegramUploads) => set({ syncTelegramUploads }),
      setUploadConcurrencyMode: (uploadConcurrencyMode) => set({ uploadConcurrencyMode }),
    }),
    {
      name: "teledrive-ui-storage",
    }
  )
);
