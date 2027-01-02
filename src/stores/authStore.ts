import { create } from "zustand";
import { clearDiskCache } from "../lib/cache/settings";
import {
  clearCachedFilesSnapshot,
  getActiveCacheChannelId,
  setActiveCacheChannelId,
} from "../lib/storage/localIndexCache";

export interface AuthAccountProfile {
  accountId?: string | null;
  displayName?: string | null;
  username?: string | null;
  isPremium?: boolean;
}

interface AuthState {
  isAuthenticated: boolean;
  phoneNumber: string | null;
  sessionString: string | null;
  apiId: number | null;
  apiHash: string | null;
  activeAccountId: string | null;
  displayName: string | null;
  username: string | null;
  isPremium: boolean;
  lastRestoreError: string | null;
  setCredentials: (apiId: number, apiHash: string) => void;
  setSession: (
    sessionString: string,
    phoneNumber: string,
    profile?: AuthAccountProfile
  ) => void;
  setAccountProfile: (profile: AuthAccountProfile) => void;
  setLastRestoreError: (error: string | null) => void;
  logout: (options?: { preserveCache?: boolean }) => void;
}

export const useAuthStore = create<AuthState>((set) => ({
  isAuthenticated: false,
  phoneNumber: null,
  sessionString: null,
  apiId: null,
  apiHash: null,
  activeAccountId: null,
  displayName: null,
  username: null,
  isPremium: false,
  lastRestoreError: null,
  setCredentials: (apiId, apiHash) => set({ apiId, apiHash }),
  setSession: (sessionString, phoneNumber, profile) =>
    set({
      sessionString,
      phoneNumber,
      isAuthenticated: true,
      lastRestoreError: null,
      activeAccountId:
        profile?.accountId !== undefined
          ? profile.accountId
          : phoneNumber.trim() || null,
      displayName: profile?.displayName ?? null,
      username: profile?.username ?? null,
      isPremium: Boolean(profile?.isPremium),
    }),
  setAccountProfile: (profile) =>
    set((state) => ({
      activeAccountId:
        profile.accountId !== undefined ? profile.accountId : state.activeAccountId,
      displayName:
        profile.displayName !== undefined ? profile.displayName : state.displayName,
      username:
        profile.username !== undefined ? profile.username : state.username,
      isPremium:
        profile.isPremium !== undefined ? Boolean(profile.isPremium) : state.isPremium,
    })),
  setLastRestoreError: (error) => set({ lastRestoreError: error }),
  logout: (options) => {
    if (!options?.preserveCache) {
      void clearCachedFilesSnapshot(getActiveCacheChannelId());
      void clearDiskCache().catch(() => {});
    }
    setActiveCacheChannelId(null);
    set({
      sessionString: null,
      phoneNumber: null,
      isAuthenticated: false,
      apiId: null,
      apiHash: null,
      activeAccountId: null,
      displayName: null,
      username: null,
      isPremium: false,
      lastRestoreError: null,
    });
  },
}));
