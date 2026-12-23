export type ViewMode = "ultra" | "detail";
export type GaugeStyle = "ring" | "bar";
export type UiScale = "compact" | "standard" | "large";
export type AnchorPosition =
  | "free"
  | "top-left"
  | "top-right"
  | "bottom-left"
  | "bottom-right"
  | "custom";

export interface WindowSettings {
  alwaysOnTop: boolean;
  launchAtLogin: boolean;
  positionLocked: boolean;
  anchor: AnchorPosition;
  customX: number;
  customY: number;
  marginPx: number;
  opacity: number;
  viewMode: ViewMode;
  gaugeStyle: GaugeStyle;
  uiScale: UiScale;
  warnThresholdPct: number;
  criticalThresholdPct: number;
}

export interface ProviderSettings {
  enabled: boolean | null;
  customCliPath: string | null;
  webviewLinked: boolean;
  autoBackgroundSync: boolean | null;
}

export type SyncFrequencyProfile = "frequent" | "balanced" | "conservative";

export interface WatcherSettings {
  passiveWatchEnabled: boolean;
  autoBackgroundSync: boolean;
  syncFrequency: SyncFrequencyProfile;
  staleWarningHours: number;
}

export interface WidgetConfig {
  window: WindowSettings;
  providers: Record<string, ProviderSettings>;
  watcher: WatcherSettings;
}

export interface QuotaMetric {
  id: string;
  shortLabel: string;
  fullLabel: string;
  usedPct: number;
  resetAt?: string;
  resetLabel: string;
}

export interface ProviderSnapshot {
  providerId: string;
  displayName: string;
  ok: boolean;
  error?: string;
  sourceMode: string;
  updatedAt: string;
  metrics: QuotaMetric[];
  extraTokens?: string;
  needsUserSync: boolean;
}

export interface ProviderDetection {
  providerId: string;
  displayName: string;
  installed: boolean;
  activeNow: boolean;
  detectedPaths: string[];
  recommendedMode: string;
  supportsWebviewSync: boolean;
  supportsLocalFetch: boolean;
  summary: string;
}

export interface PlatformInfo {
  os: string;
  sessionType: string;
  desktopEnv: string;
  configPath: string;
  positionRestoreSupported: boolean;
}

export interface RefreshPayload {
  snapshots: Record<string, ProviderSnapshot>;
}

export interface ProviderWatcherStatus {
  providerId: string;
  lastDetectedAt?: string;
  nextAllowedAt?: string;
  lastBgSyncAt?: string;
  lastBgOutcome: string;
  lastBgDetail?: string;
}
