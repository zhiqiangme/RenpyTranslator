export type PageId = 'games' | 'api' | 'local' | 'advanced' | 'update' | 'data';

export const LOCAL_PROVIDER_ID = '__local_managed__';
export const LOCAL_MODEL_ID = 'local-managed';

export type ThemeMode = 'system' | 'light' | 'dark';

export type BusyTask =
  | 'browse-game'
  | 'load-game'
  | 'browse-pack'
  | 'browse-font'
  | 'inspect-drop'
  | 'install'
  | 'uninstall'
  | 'save-config'
  | 'restore-defaults'
  | 'refresh-catalog'
  | 'fetch-models'
  | 'test-api'
  | 'check-update'
  | 'apply-update'
  | 'validate-pack'
  | 'export-cache'
  | 'clear-cache'
  | 'list-backups'
  | 'restore-backup'
  | 'export-log'
  | 'open-dir'
  | 'local-save'
  | 'local-detect'
  | 'local-refresh-catalog'
  | 'local-download-runtime'
  | 'local-download-model'
  | 'local-import-gguf'
  | 'local-scan'
  | 'local-remove-model'
  | 'local-start'
  | 'local-stop'
  | 'local-test';

export interface ThemeState {
  mode: ThemeMode;
  display_name: string;
  is_dark: boolean;
  system_prefers_dark: boolean;
}

export interface ModelOption {
  id: string;
  label: string;
}

export interface Provider {
  id: string;
  name: string;
  url: string;
  model: string;
  models: ModelOption[];
}

export interface ProviderCatalog {
  schema_version: number;
  updated_at: string;
  items: Provider[];
  source: string;
  from_cache: boolean;
}

export interface CatalogRefreshResult {
  updated: boolean;
  skipped: boolean;
  catalog: ProviderCatalog | null;
  message: string;
}

export interface ParamsView {
  batch_size: string;
  batch_wait_ms: string;
  request_timeout_seconds: string;
  retry_cooldown_seconds: string;
  temperature: string;
  max_output_tokens: string;
  enabled: boolean;
  thinking_enabled: boolean;
  json_response_format: boolean;
  pending_text: string;
  system_prompt: string;
  protected_names: string;
  skip_patterns: string;
}

export interface ConfigView {
  base_url: string;
  model: string;
  has_encrypted_key: boolean;
  font: string;
  font_preset: number;
  params: ParamsView;
}

export interface InstallationState {
  status: string;
  bundled: boolean;
  custom_pack: boolean;
  custom_directory: string;
}

export interface BootstrapPayload {
  manager_version: string;
  resource_version: string;
  theme: ThemeState;
  notice_install_success: boolean;
  games_history: string[];
  catalog: ProviderCatalog;
  config: ConfigView;
  local_snapshot: LocalModelPageSnapshot;
}

export interface CloseWindowResult {
  closed: boolean;
  minimized_to_tray: boolean;
  show_tray_hint: boolean;
}

export interface CacheStats {
  runtime_exists: boolean;
  runtime_entries: number;
  runtime_bytes: number;
  pretranslated_exists: boolean;
  pretranslated_entries: number;
  pretranslated_bytes: number;
  backup_count: number;
}

export interface BackupEntry {
  id: string;
  created_at: string;
  files: string[];
  absent_files: string[];
  total_bytes: number;
}

export interface RestoreBackupResult {
  restored_files: number;
  loaded: LoadedGamePayload;
}

export type DroppedItem =
  | { kind: 'game_root'; root: string }
  | { kind: 'font_file'; path: string }
  | { kind: 'gguf_model'; path: string }
  | { kind: 'translation_pack'; directory: string };

export interface LoadedGamePayload {
  root: string;
  config: ConfigView;
  installation: InstallationState;
  games_history: string[];
  cache_stats: CacheStats;
}

export interface ApiKeyDraft {
  address: string;
  value: string;
}

export interface ConfigFormInput {
  root: string;
  base_url: string;
  model: string;
  new_api_key: ApiKeyDraft;
  clear_key: boolean;
  batch_size: string;
  batch_wait_ms: string;
  request_timeout_seconds: string;
  retry_cooldown_seconds: string;
  temperature: string;
  max_output_tokens: string;
  enabled: boolean;
  thinking_enabled: boolean;
  json_response_format: boolean;
  pending_text: string;
  system_prompt: string;
  protected_names: string;
  skip_patterns: string;
}

export interface InstallInput {
  form: ConfigFormInput;
  pack_index: number;
  custom_pack_directory: string;
  font_preset: number;
  custom_font_path: string;
}

export const CANCELLED_ERR_MSG = '已取消当前网络请求。';

export interface InstallResult {
  imported_count: number;
  loaded: LoadedGamePayload;
}

export interface FetchModelsInput {
  base_url: string;
  new_api_key: ApiKeyDraft;
  clear_key: boolean;
  timeout_seconds: string;
}

export interface ApiTestResult {
  translation: string;
  elapsed_ms: number;
}

export interface ReleaseInfo {
  available: boolean;
  tag: string;
  notes: string;
  zip_url: string;
  hash_url: string;
  status: string;
}

export interface UpdateProgress {
  stage: 'downloading' | 'verifying' | 'extracting' | 'launching' | string;
  downloaded: number;
  total: number | null;
  message: string;
}

export type LogLevel = 'info' | 'success' | 'error';

export interface LogEntry {
  id: number;
  time: string;
  message: string;
  level: LogLevel;
}

export type ToastTone = 'info' | 'success' | 'warning' | 'error';

export interface ToastItem {
  id: number;
  tone: ToastTone;
  message: string;
}

export const SYSTEM_FONT_LABELS = [
  '微软雅黑（系统字体，默认）',
  '宋体（系统字体）',
  '等线（系统字体，Win10 及以上）',
  '楷体（系统字体）',
] as const;

export const CUSTOM_FONT_PRESET = SYSTEM_FONT_LABELS.length;

// ─── 本地模型托管相关类型 ─────────────────────────────────────────────────────

export type RuntimeBackend = 'vulkan' | 'cuda' | 'cpu';
export type DownloadSource = 'mirror' | 'official';
export type ModelFit = 'recommended' | 'fits_vram' | 'tight_offload' | 'too_large';

export interface GpuInfo {
  name: string;
  vendor: string;
  vram_mb: number;
  shared_mem_mb: number;
}

export interface HardwareInfo {
  cpu_name: string;
  cpu_threads: number;
  total_ram_mb: number;
  avail_ram_mb: number;
  gpus: GpuInfo[];
  primary_gpu: GpuInfo | null;
}

export interface HardwareRecommendation {
  recommended_backend: RuntimeBackend;
  recommended_model_id: string;
  usable_vram_mb: number;
  summary: string;
}

export interface LocalModelPreset {
  id: string;
  name: string;
  quant: string;
  tier: string;
  size_bytes: number;
  min_vram_mb: number;
  recommended_vram_min_mb: number;
  recommended_vram_max_mb: number;
  min_ram_mb: number;
  uncensored: boolean;
  disable_thinking: boolean;
  recommended_batch_size: number;
  repo: string;
  filename: string;
  sha256: string;
  description: string;
}

export interface LocalModelCatalog {
  schema_version: number;
  updated_at: string;
  models: LocalModelPreset[];
  source: string;
  from_cache: boolean;
}

export interface LocalCatalogRefreshResult {
  updated: boolean;
  skipped: boolean;
  catalog: LocalModelCatalog | null;
  message: string;
}

export interface CustomLocalModel {
  id: string;
  name: string;
  path: string;
  size_bytes: number;
  source: string;
  disable_thinking: boolean;
}

export interface LocalModelSettings {
  enabled: boolean;
  backend: RuntimeBackend;
  port: number;
  models_dir: string;
  runtime_dir: string;
  custom_server_path: string;
  download_source: DownloadSource;
  active_model_id: string;
  custom_models: CustomLocalModel[];
  unload_after_game_exit_enabled: boolean;
  unload_after_game_exit_secs: number;
  idle_unload_enabled: boolean;
  idle_unload_minutes: number;
  ctx_size: number;
  gpu_layers: number;
  disable_thinking: boolean;
  tray_hint_shown: boolean;
}

export interface RuntimeStatus {
  installed: boolean;
  backend: RuntimeBackend;
  server_path: string;
  version: string;
  is_custom_path: boolean;
}

export interface LocalRuntimeSnapshot {
  phase: 'disabled' | 'standby' | 'starting' | 'running' | 'error' | string;
  gateway_listening: boolean;
  gateway_port: number;
  loaded_model_id: string;
  loaded_model_name: string;
  loaded_model_path: string;
  active_game_pids: number[];
  exit_unload_countdown_secs: number | null;
  idle_unload_countdown_secs: number | null;
  last_error: string;
  total_requests: number;
  last_latency_ms: number | null;
  last_tokens_per_sec: number | null;
}

export interface LocalLogEntry {
  id: number;
  time: string;
  level: 'info' | 'success' | 'warning' | 'error' | string;
  message: string;
}

export interface PresetModelView extends LocalModelPreset {
  downloaded: boolean;
  part_bytes: number;
  local_path: string;
  fit: ModelFit;
  fit_label: string;
  is_recommended: boolean;
}

export interface CustomModelView extends CustomLocalModel {
  exists: boolean;
  fit: ModelFit;
  fit_label: string;
  can_delete_file: boolean;
}

export interface LocalModelPageSnapshot {
  hardware: HardwareInfo;
  recommendation: HardwareRecommendation;
  catalog: LocalModelCatalog;
  settings: LocalModelSettings;
  runtime: RuntimeStatus;
  engine: LocalRuntimeSnapshot;
  models_dir_free_bytes: number | null;
  presets: PresetModelView[];
  custom_models: CustomModelView[];
  logs: LocalLogEntry[];
}

export interface LocalDownloadProgress {
  kind: 'runtime' | 'model' | string;
  target_id: string;
  stage: 'fetching' | 'downloading' | 'verifying' | 'extracting' | 'done' | string;
  downloaded: number;
  total: number | null;
  speed_bps: number;
  message: string;
}

export interface ScanModelsResult {
  added_count: number;
  total_found: number;
  snapshot: LocalModelPageSnapshot;
}
