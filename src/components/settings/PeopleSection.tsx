import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  BatteryCharging,
  HardDrive,
  Loader2,
  Merge,
  Pencil,
  ScanFace,
  ShieldCheck,
  Square,
  Trash2,
  Users,
  Check,
  X,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Progress } from "@/components/ui/progress";
import { cn } from "@/lib/utils";
import { useAuthStore } from "@/stores/authStore";
import { useFileStore } from "@/stores/fileStore";
import {
  isLocalFaceDetectionSupported,
  isPhotoCandidateForFaces,
} from "@/lib/faces/faceDetector";
import type { FaceScanProgress } from "@/lib/faces/scanController";
import {
  clearLocalFaceIndex,
  getClustersForChannel,
  getFacesForChannel,
  getMediaStatusesForChannel,
  mergeLocalClusters,
  renameLocalCluster,
} from "@/lib/faces/localFaceStore";
import type { FaceCluster, StoredFaceRecord } from "@/lib/faces/types";

const CHARGING_ONLY_PREF_KEY = "teledrive_face_scan_charging_only";

function loadChargingOnlyPref(): boolean {
  try {
    const raw = localStorage.getItem(CHARGING_ONLY_PREF_KEY);
    return raw === null ? true : raw === "true";
  } catch {
    return true;
  }
}

export default function PeopleSection() {
  const { t } = useTranslation("settings");
  const phoneNumber = useAuthStore((s) => s.phoneNumber);
  const supported = isLocalFaceDetectionSupported();

  const [channelId, setChannelId] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [indexedMediaCount, setIndexedMediaCount] = useState(0);
  const [faces, setFaces] = useState<StoredFaceRecord[]>([]);
  const [clusters, setClusters] = useState<FaceCluster[]>([]);
  const [chargingOnly, setChargingOnly] = useState<boolean>(loadChargingOnlyPref);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [nameDraft, setNameDraft] = useState("");
  const [mergeSourceId, setMergeSourceId] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);
  const [scanProgress, setScanProgress] = useState<FaceScanProgress | null>(null);
  const scanAbortRef = useRef<AbortController | null>(null);
  const storeFiles = useFileStore((s) => s.files);
  const photoCandidateCount = storeFiles.filter((f) => isPhotoCandidateForFaces(f)).length;

  useEffect(() => {
    return () => {
      scanAbortRef.current?.abort();
    };
  }, []);

  async function handleScanExistingPhotos() {
    if (!channelId || scanning) return;
    const controller = new AbortController();
    scanAbortRef.current = controller;
    setScanning(true);
    setScanProgress(null);
    try {
      const { runRemoteThumbnailFaceScan } = await import("@/lib/faces/scanController");
      const result = await runRemoteThumbnailFaceScan({
        channelId,
        files: storeFiles,
        batchSize: 20,
        chargingOnly: false,
        signal: controller.signal,
        onProgress: (p) => setScanProgress(p),
      });
      setScanProgress(result);
      await reload(channelId);
      if (result.stoppedReason === "low_memory") {
        toast.warning("Scan paused automatically to free device memory.");
      } else if (result.stoppedReason === "unsupported") {
        toast.info("On-device face detection is unavailable on this runtime.");
      } else if (result.scanned === 0) {
        toast.info("All eligible existing photos are already indexed.");
      } else {
        toast.success(`Scanned ${result.scanned} photo(s), found ${result.facesFound} face(s).`);
      }
    } finally {
      scanAbortRef.current = null;
      setScanning(false);
    }
  }

  const reload = useCallback(async (cid: string) => {
    setLoading(true);
    try {
      const [statuses, storedFaces, storedClusters] = await Promise.all([
        getMediaStatusesForChannel(cid),
        getFacesForChannel(cid),
        getClustersForChannel(cid),
      ]);
      setIndexedMediaCount(statuses.length);
      setFaces(storedFaces);
      setClusters(storedClusters.sort((a, b) => b.count - a.count));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    let active = true;
    void (async () => {
      try {
        const { getStorageChannelId } = await import("@/lib/telegram/channelManager");
        const cid = (await getStorageChannelId(phoneNumber)) ?? null;
        if (!active) return;
        setChannelId(cid);
        if (cid) {
          await reload(cid);
        } else {
          setLoading(false);
        }
      } catch {
        if (active) setLoading(false);
      }
    })();
    return () => {
      active = false;
    };
  }, [phoneNumber, reload]);

  function toggleChargingOnly() {
    const next = !chargingOnly;
    setChargingOnly(next);
    try {
      localStorage.setItem(CHARGING_ONLY_PREF_KEY, String(next));
    } catch {
      /* ignore */
    }
  }

  async function handleClear() {
    if (!channelId) return;
    await clearLocalFaceIndex(channelId);
    toast.success(t("people.toasts.cleared"));
    await reload(channelId);
  }

  async function handleSaveRename(clusterId: string) {
    if (!channelId) return;
    await renameLocalCluster(clusterId, nameDraft);
    setEditingId(null);
    setNameDraft("");
    await reload(channelId);
  }

  async function handleMergeInto(targetId: string) {
    if (!channelId || !mergeSourceId || mergeSourceId === targetId) return;
    const res = await mergeLocalClusters(targetId, mergeSourceId, { force: false });
    if (!res.merged && res.reason === "co_occurrence_conflict") {
      toast.warning(t("people.toasts.mergeBlocked"));
      setMergeSourceId(null);
      return;
    }
    toast.success(t("people.toasts.merged"));
    setMergeSourceId(null);
    await reload(channelId);
  }

  const faceById = new Map(faces.map((f) => [f.id, f]));

  return (
    <div className="space-y-6 select-none">
      <div>
        <h3 className="text-base font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
          {t("people.title")}
        </h3>
        <p className="text-sm text-[#444746] dark:text-[#C4C7C5] mt-1">
          {t("people.description")}
        </p>
      </div>

      {/* Zero-bloat privacy & footprint card */}
      <div className="p-5 bg-[#F0F4F9] dark:bg-[#060709] border border-slate-200/70 dark:border-white/[0.06] rounded-2xl flex items-start gap-3.5 text-xs text-[#444746] dark:text-[#C4C7C5]">
        <ShieldCheck className="h-5 w-5 text-emerald-600 dark:text-emerald-400 shrink-0 mt-0.5" />
        <div className="space-y-1 leading-relaxed">
          <p className="font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
            {t("people.privacyTitle")}
          </p>
          <p>{t("people.privacyBody")}</p>
        </div>
      </div>

      {/* Stats + Lightweight Controls */}
      <div className="p-4 sm:p-6 bg-white dark:bg-[#0c0d0f] border border-slate-200/90 dark:border-white/[0.06] rounded-2xl space-y-5 shadow-xs">
        <div className="grid grid-cols-3 gap-3 text-center">
          <div className="p-3 rounded-xl bg-slate-50 dark:bg-[#060709] border border-slate-200/70 dark:border-white/[0.06]">
            <p className="text-lg font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
              {loading ? "—" : indexedMediaCount}
            </p>
            <p className="text-[11px] text-[#747775] dark:text-[#9aa0a6]">
              {t("people.stats.photos")}
            </p>
          </div>
          <div className="p-3 rounded-xl bg-slate-50 dark:bg-[#060709] border border-slate-200/70 dark:border-white/[0.06]">
            <p className="text-lg font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
              {loading ? "—" : faces.length}
            </p>
            <p className="text-[11px] text-[#747775] dark:text-[#9aa0a6]">
              {t("people.stats.faces")}
            </p>
          </div>
          <div className="p-3 rounded-xl bg-slate-50 dark:bg-[#060709] border border-slate-200/70 dark:border-white/[0.06]">
            <p className="text-lg font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
              {loading ? "—" : clusters.length}
            </p>
            <p className="text-[11px] text-[#747775] dark:text-[#9aa0a6]">
              {t("people.stats.people")}
            </p>
          </div>
        </div>

        <div className="flex items-center justify-between gap-3 pt-1">
          <div className="flex items-start gap-2.5">
            <HardDrive className="h-4 w-4 text-[#0B57D0] dark:text-[#8ab4f8] shrink-0 mt-0.5" />
            <div className="text-xs">
              <p className="font-medium text-[#1F1F1F] dark:text-[#E3E3E3]">
                {t("people.engineLabel")}
              </p>
              <p className="text-[11px] text-[#747775] dark:text-[#9aa0a6]">
                {supported ? t("people.engineReady") : t("people.engineUnavailable")}
              </p>
            </div>
          </div>
          <span
            className={cn(
              "text-[11px] font-medium px-2.5 py-0.5 rounded-full border shrink-0",
              supported
                ? "bg-emerald-50 dark:bg-emerald-950/40 text-emerald-700 dark:text-emerald-300 border-emerald-200/60 dark:border-emerald-700/40"
                : "bg-slate-100 dark:bg-white/[0.06] text-[#444746] dark:text-[#C4C7C5] border-slate-200/80 dark:border-white/[0.08]",
            )}
          >
            {supported ? "0 KB" : t("people.unavailableBadge", "Unavailable")}
          </span>
        </div>

        <div className="flex items-center justify-between gap-3">
          <div className="flex items-start gap-2.5">
            <BatteryCharging className="h-4 w-4 text-[#0B57D0] dark:text-[#8ab4f8] shrink-0 mt-0.5" />
            <div className="text-xs">
              <p id="people-charging-label" className="font-medium text-[#1F1F1F] dark:text-[#E3E3E3]">
                {t("people.chargingOnly")}
              </p>
              <p className="text-[11px] text-[#747775] dark:text-[#9aa0a6]">
                {t("people.chargingOnlyHint")}
              </p>
            </div>
          </div>
          <button
            type="button"
            role="switch"
            aria-checked={chargingOnly}
            aria-labelledby="people-charging-label"
            onClick={toggleChargingOnly}
            className={cn(
              "relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors cursor-pointer",
              chargingOnly ? "bg-[#0B57D0]" : "bg-slate-300 dark:bg-white/[0.15]",
            )}
          >
            <span
              className={cn(
                "inline-block h-5 w-5 rounded-full bg-white shadow transition-transform",
                chargingOnly ? "translate-x-5" : "translate-x-0.5",
              )}
            />
          </button>
        </div>

        <div className="flex flex-col gap-3 pt-3 border-t border-slate-200/80 dark:border-white/[0.06]">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p className="text-[11px] text-[#747775] dark:text-[#9aa0a6]">
              {!supported
                ? photoCandidateCount > 0
                  ? `${photoCandidateCount} photo(s) in Drive · ${t("people.scanUnavailableHint", "scanning requires Android or a Chromium browser.")}`
                  : t("people.scanUnavailableHint", "Scanning requires Android or a Chromium browser.")
                : photoCandidateCount > 0
                  ? `${photoCandidateCount} existing photo(s) eligible · scans tiny thumbnails only`
                  : t("people.modelHint")}
            </p>
            <div className="flex items-center gap-2 shrink-0">
              {scanning ? (
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => scanAbortRef.current?.abort()}
                  className="rounded-full text-xs h-9 px-3.5 cursor-pointer"
                >
                  <Square className="h-3 w-3 mr-1.5" />
                  {t("people.stopScan", "Stop")}
                </Button>
              ) : (
                <Button
                  size="sm"
                  disabled={!channelId || !supported || photoCandidateCount === 0}
                  onClick={() => void handleScanExistingPhotos()}
                  className="rounded-full text-xs h-9 px-3.5 bg-[#0B57D0] hover:bg-[#0842A0] text-white cursor-pointer"
                >
                  <ScanFace className="h-3.5 w-3.5 mr-1.5" />
                  {t("people.scanPhotos", "Scan photos")}
                </Button>
              )}
              <Button
                size="sm"
                variant="outline"
                disabled={!channelId || scanning || (indexedMediaCount === 0 && faces.length === 0)}
                onClick={() => void handleClear()}
                className="rounded-full text-xs h-9 px-3.5 text-rose-600 dark:text-rose-400 border-rose-200 dark:border-rose-900/50 hover:bg-rose-50 dark:hover:bg-rose-950/30 shrink-0 cursor-pointer"
              >
                <Trash2 className="h-3.5 w-3.5 mr-1.5" />
                {t("people.clearIndex")}
              </Button>
            </div>
          </div>
          {(scanning || (scanProgress && scanProgress.total > 0)) && (
            <div className="space-y-1">
              <div className="flex items-center justify-between text-[11px] text-[#444746] dark:text-[#C4C7C5]">
                <span className="inline-flex items-center gap-1.5">
                  {scanning && <Loader2 className="h-3 w-3 animate-spin" />}
                  {scanProgress
                    ? `${scanProgress.scanned}/${scanProgress.total} scanned · ${scanProgress.facesFound} face(s)`
                    : "Fetching thumbnails locally…"}
                </span>
              </div>
              <Progress
                value={
                  scanProgress && scanProgress.total > 0
                    ? Math.round((scanProgress.scanned / scanProgress.total) * 100)
                    : 15
                }
                className="h-1.5"
              />
            </div>
          )}
        </div>
      </div>

      {/* People clusters */}
      <div className="p-4 sm:p-6 bg-white dark:bg-[#0c0d0f] border border-slate-200/90 dark:border-white/[0.06] rounded-2xl space-y-4 shadow-xs">
        <div className="flex items-center gap-2">
          <Users className="h-4 w-4 text-[#0B57D0] dark:text-[#8ab4f8]" />
          <h4 className="text-sm font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
            {t("people.clustersTitle")}
          </h4>
        </div>
        {clusters.length === 0 ? (
          <p className="text-xs text-[#747775] dark:text-[#8E918F] italic">{t("people.clustersEmpty")}</p>
        ) : (
          <ul className="space-y-2">
            {clusters.map((cluster) => {
              const cover = cluster.coverFaceId ? faceById.get(cluster.coverFaceId) : undefined;
              const isEditing = editingId === cluster.id;
              const isMergeSource = mergeSourceId === cluster.id;
              return (
                <li
                  key={cluster.id}
                  className="flex items-center gap-3 p-2.5 rounded-xl bg-slate-50 dark:bg-[#060709] border border-slate-200/70 dark:border-white/[0.06]"
                >
                  {cover?.faceCrop ? (
                    <img
                      src={cover.faceCrop}
                      alt={cluster.name || t("people.unnamed")}
                      className="h-10 w-10 rounded-full object-cover shrink-0 border border-slate-200/80 dark:border-white/[0.1]"
                    />
                  ) : (
                    <div className="h-10 w-10 rounded-full bg-[#C2E7FF]/60 dark:bg-[#004A77]/40 flex items-center justify-center shrink-0">
                      <Users className="h-4 w-4 text-[#0B57D0] dark:text-[#8ab4f8]" />
                    </div>
                  )}
                  <div className="flex-1 min-w-0">
                    {isEditing ? (
                      <div className="flex items-center gap-1.5">
                        <Input
                          value={nameDraft}
                          onChange={(e) => setNameDraft(e.target.value)}
                          placeholder={t("people.namePlaceholder")}
                          className="h-8 text-xs"
                          onKeyDown={(e) => {
                            if (e.key === "Enter") void handleSaveRename(cluster.id);
                          }}
                        />
                        <Button size="icon" variant="ghost" className="h-8 w-8" aria-label={t("people.saveName", "Save name")} onClick={() => void handleSaveRename(cluster.id)}>
                          <Check className="h-3.5 w-3.5" />
                        </Button>
                        <Button size="icon" variant="ghost" className="h-8 w-8" aria-label={t("people.cancelRename", "Cancel rename")} onClick={() => setEditingId(null)}>
                          <X className="h-3.5 w-3.5" />
                        </Button>
                      </div>
                    ) : (
                      <>
                        <p className="text-xs font-medium text-[#1F1F1F] dark:text-[#E3E3E3] truncate">
                          {cluster.name || t("people.unnamed")}
                        </p>
                        <p className="text-[11px] text-[#747775] dark:text-[#9aa0a6]">
                          {t("people.clusterMeta", {
                            count: cluster.count,
                            kernels: cluster.kernelIds?.length ?? 1,
                          })}
                        </p>
                      </>
                    )}
                  </div>
                  {!isEditing && (
                    <div className="flex items-center gap-1 shrink-0">
                      <Button
                        size="icon"
                        variant="ghost"
                        className="h-9 w-9 sm:h-7 sm:w-7"
                        onClick={() => {
                          setEditingId(cluster.id);
                          setNameDraft(cluster.name);
                        }}
                        aria-label={t("people.rename")}
                      >
                        <Pencil className="h-3.5 w-3.5" />
                      </Button>
                      {mergeSourceId && !isMergeSource ? (
                        <Button
                          size="sm"
                          variant="outline"
                          className="h-8 rounded-full text-[11px] px-2.5"
                          onClick={() => void handleMergeInto(cluster.id)}
                        >
                          {t("people.mergeHere")}
                        </Button>
                      ) : (
                        <Button
                          size="icon"
                          variant="ghost"
                          className={cn("h-9 w-9 sm:h-7 sm:w-7", isMergeSource && "text-[#0B57D0]")}
                          onClick={() => setMergeSourceId(isMergeSource ? null : cluster.id)}
                          aria-label={t("people.merge")}
                        >
                          <Merge className="h-3.5 w-3.5" />
                        </Button>
                      )}
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </div>
  );
}
