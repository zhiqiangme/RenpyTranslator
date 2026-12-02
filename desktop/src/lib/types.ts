export type PageId = 'games' | 'api' | 'advanced' | 'update' | 'data';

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
  | 'open-dir';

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
