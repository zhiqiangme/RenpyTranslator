export type PageId =
  | 'games'
  | 'api'
  | 'magpie'
  | 'local'
  | 'pretranslate'
  | 'advanced'
  | 'update'
  | 'data'
  | 'logs';

export const LOCAL_PROVIDER_ID = '__local_managed__';
export const LOCAL_MODEL_ID = 'local-managed';
export const MAGPIE_PROVIDER_ID = 'magpie-local';
export const MAGPIE_BASE_URL = 'http://127.0.0.1:3425/v1';
export const MAGPIE_OPENCODE_FREE_MODEL = 'group/renpy-opencode-free';
export const GENERIC_PACK_ID = 'custom';
export const CUSTOM_FOLDER_PACK_ID = 'folder';

export interface BundledPackInfo {
  id: string;
  name: string;
  has_extra_scripts: boolean;
}

export interface ValidateTranslationsResult {
  label: string;
  count: number;
  pack_count: number;
}

export interface MagpieStatus {
  base_url: string;
  version: string | null;
  cli_available: boolean;
  web_available: boolean;
  winget_available: boolean;
  managed_by_app: boolean;
}

export interface MagpieHostEvent {
  hosted: boolean;
}

export interface MagpieInstallProgress {
  stage: string;
  message: string;
  detail: string;
  percent: number | null;
}

export interface MagpieSetupProgress {
  stage: string;
  message: string;
  detail: string;
  percent: number | null;
}

export interface MagpieSetupFreeResult {
  status: MagpieStatus;
  model: string;
  models: string[];
  installed_cli: boolean;
  installed_plugin: boolean;
  signed_in: boolean;
  group_created: boolean;
}

export type MagpieExitAction = 'none' | 'auto_stop' | 'prompt_orphan';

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
  | 'launch-game'
  | 'local-save'
  | 'local-detect'
  | 'local-refresh-catalog'
  | 'local-download-runtime'
  | 'local-download-model'
  | 'local-import-gguf'
  | 'local-import-model'
  | 'local-scan'
  | 'local-external-llama'
  | 'local-external-engine'
  | 'local-detect-engine'
  | 'local-remove-model'
  | 'local-start'
  | 'local-stop'
  | 'local-test'
  | 'pretranslate-extract'
  | 'pretranslate-import-queue'
  | 'pretranslate-export-chunks'
  | 'pretranslate-parse'
  | 'pretranslate-commit'
  | 'pretranslate-export-pack'
  | 'pretranslate-auto-batch'
  | 'pretranslate-skill';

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
  toggle_key: string;
  hud_key: string;
  system_prompt: string;
  protected_names: string;
  skip_patterns: string;
}

export interface ConfigView {
  base_url: string;
  use_magpie: boolean;
  model: string;
  has_encrypted_key: boolean;
  font: string;
  font_preset: number;
  params: ParamsView;
}

export interface InstallationState {
  installed: boolean;
  config_corrupt: boolean;
  status: string;
  config_missing: boolean;
  pack: string;
  bundled: boolean;
  bundled_pack_id: string | null;
  detected_pack_id: string | null;
  detection_reason: string | null;
  update_available: boolean;
  custom_pack: boolean;
  custom_directory: string;
}

export interface BootstrapPayload {
  manager_version: string;
  resource_version: string;
  theme: ThemeState;
  notice_install_success: boolean;
  games_history: string[];
  bundled_packs: BundledPackInfo[];
  pack_warning: string | null;
  config: ConfigView;
  local_snapshot: LocalModelPageSnapshot;
}

export interface CloseWindowResult {
  closed: boolean;
  minimized_to_tray: boolean;
  show_tray_hint: boolean;
  tray_reason: 'local' | 'magpie' | 'both' | '' | string;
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
  | { kind: 'basalt_model'; path: string }
  | { kind: 'basalt_config'; path: string }
  | { kind: 'strata_profile'; path: string }
  | { kind: 'llama_cpp'; path: string }
  | { kind: 'basalt_engine'; path: string }
  | { kind: 'strata_engine'; path: string }
  | { kind: 'translation_pack'; directory: string };

export interface LoadedGamePayload {
  has_saved_config: boolean;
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
  use_magpie: boolean;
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
  toggle_key: string;
  hud_key: string;
  system_prompt: string;
  protected_names: string;
  skip_patterns: string;
}

export interface InstallInput {
  form: ConfigFormInput;
  pack: string;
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
  use_magpie: boolean;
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

export type LocalEngineKind = 'llama_cpp' | 'basalt' | 'strata';
export type LocalModelFormat = 'gguf' | 'basalt_pack' | 'basalt_config' | 'strata_profile';
export type BasaltKvCache = 'auto' | 'fp16' | 'int8' | 'fp8' | 'nvfp4';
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
  format: LocalModelFormat;
  api_model_name: string;
}

export interface LocalModelSettings {
  enabled: boolean;
  engine: LocalEngineKind;
  backend: RuntimeBackend;
  port: number;
  models_dir: string;
  runtime_dir: string;
  custom_server_path: string;
  custom_server_version: string;
  basalt_server_path: string;
  basalt_server_version: string;
  basalt_python_path: string;
  basalt_kv_cache: BasaltKvCache;
  strata_server_path: string;
  strata_server_version: string;
  strata_python_path: string;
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
  engine: LocalEngineKind;
  backend: RuntimeBackend;
  server_path: string;
  version: string;
  is_custom_path: boolean;
  python_path: string;
  python_ready: boolean;
  python_note: string;
}

export interface LocalRuntimeSnapshot {
  phase: 'disabled' | 'standby' | 'starting' | 'running' | 'error' | string;
  active_engine: LocalEngineKind;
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
  can_delete_file: boolean;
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
  has_blackwell_gpu: boolean;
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

export interface DetectEngineResult {
  found: boolean;
  path: string;
  message: string;
  snapshot: LocalModelPageSnapshot;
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

// ─── 离线预译文工作台相关类型 ─────────────────────────────────────────────────

export interface ExtractStats {
  disk_rpy_files: number;
  rpa_files_scanned: number;
  rpa_rpy_files: number;
  rpyc_files_found: number;
  compiled_read: number;
  compiled_failed: number;
  compiled_texts: number;
  rpyc_only: boolean;
  characters_found: number;
  total_candidates: number;
  skipped_existing: number;
  queued_count: number;
  warnings: string[];
}

export interface QueueItem {
  index: number;
  source: string;
  kind: string;
  speaker: string;
  speaker_name: string;
  file: string;
  line: number;
  label: string;
}

export interface ChunkSummary {
  chunk_index: number;
  start_index: number;
  end_index: number;
  total: number;
  translated: number;
  warning_count: number;
  file_hint: string;
  status: 'empty' | 'partial' | 'done' | 'warning' | string;
}

export interface PretranslateSessionView {
  queue_id: string;
  exists: boolean;
  game_root: string;
  game_name: string;
  workspace_dir: string;
  chunk_size: number;
  include_already_translated: boolean;
  extracted_at: string;
  stats: ExtractStats;
  detected_characters: string[];
  protected_names: string[];
  total_items: number;
  translated_count: number;
  draft_total_count: number;
  game_pretranslated_count: number;
  game_cache_count: number;
  default_pack_root: string;
  chunks: ChunkSummary[];
}

export interface QualityWarning {
  code: string;
  severity: 'error' | 'warning' | string;
  message: string;
}

export interface ChunkItemView extends QueueItem {
  draft_revision: string;
  translation: string;
  warnings: QualityWarning[];
}

export interface ChunkDetail {
  queue_id: string;
  chunk_index: number;
  start_index: number;
  end_index: number;
  items: ChunkItemView[];
}

export interface ParsedEntry {
  draft_revision: string;
  index: number;
  source: string;
  speaker_name: string;
  file: string;
  translation: string;
  warnings: QualityWarning[];
}

export interface ParsePreview {
  overwrite_count: number;
  queue_id: string;
  detected_format: string;
  format_note: string;
  entries: ParsedEntry[];
  missing_indices: number[];
  out_of_range_indices: number[];
  error_count: number;
  warning_count: number;
  valid_count: number;
}

export interface DraftEntryInput {
  draft_revision: string;
  source: string;
  translation: string;
}

export interface CommitDraftResult {
  saved_count: number;
  skipped_empty_count: number;
  session: PretranslateSessionView;
}

export interface ExportChunksResult {
  output_dir: string;
  files: string[];
  exported_chunks: number;
  exported_items: number;
}

export interface ExportPackOptions {
  custom_output_dir: string | null;
  merge_existing_pretranslated: boolean;
  merge_existing_cache: boolean;
}

export interface ExportPackResult {
  output_dir: string;
  jsonl_path: string;
  total_entries: number;
  draft_entries: number;
  merged_existing_entries: number;
}

export interface PretranslateBatchProgress {
  completed_items: number;
  total_items: number;
  current_batch: number;
  total_batches: number;
  saved_in_run: number;
  failed_items: number;
  message: string;
}

export interface AutoBatchResult {
  cancelled: boolean;
  translated_in_run: number;
  failed_in_run: number;
  unprocessed: number;
  last_error: string;
  session: PretranslateSessionView;
}
