import { invoke } from '@tauri-apps/api/core';
import type {
  ApiTestResult,
  BackupEntry,
  BootstrapPayload,
  CacheStats,
  CatalogRefreshResult,
  CloseWindowResult,
  ConfigFormInput,
  ConfigView,
  DroppedItem,
  FetchModelsInput,
  InstallInput,
  InstallResult,
  LoadedGamePayload,
  LocalCatalogRefreshResult,
  LocalModelPageSnapshot,
  LocalModelSettings,
  ModelOption,
  ParamsView,
  ReleaseInfo,
  RestoreBackupResult,
  RuntimeBackend,
  ScanModelsResult,
  ThemeMode,
  ThemeState,
} from './types';

export const api = {
  bootstrap: () => invoke<BootstrapPayload>('bootstrap'),
  windowReady: () => invoke<void>('window_ready'),
  finishWindowClose: () => invoke<CloseWindowResult>('finish_window_close'),
  setThemeMode: (mode: ThemeMode) => invoke<ThemeState>('set_theme_mode', { mode }),
  refreshSystemTheme: () => invoke<ThemeState>('refresh_system_theme'),
  setInstallSuccessNotice: (enabled: boolean) =>
    invoke<void>('set_install_success_notice', { enabled }),
  setBusy: (busy: boolean) => invoke<void>('set_busy', { busy }),
  cancelNetworkTask: () => invoke<boolean>('cancel_network_task'),

  loadGame: (root: string) => invoke<LoadedGamePayload>('load_game', { root }),
  removeGameHistory: (root: string) =>
    invoke<string[]>('remove_game_history', { root }),
  validateFontFile: (path: string, root?: string) =>
    invoke<string>('validate_font_file', { path, root: root ?? null }),
  inspectDroppedPath: (path: string) =>
    invoke<DroppedItem>('inspect_dropped_path', { path }),
  validateTranslationDir: (directory: string) =>
    invoke<string>('validate_translation_dir', { directory }),
  restoreDefaultParams: (bundled: boolean) =>
    invoke<ParamsView>('restore_default_params', { bundled }),
  saveConfig: (input: ConfigFormInput) => invoke<ConfigView>('save_config', { input }),
  installMod: (input: InstallInput) => invoke<InstallResult>('install_mod', { input }),
  uninstallMod: (root: string, removeData: boolean) =>
    invoke<LoadedGamePayload>('uninstall_mod', { root, removeData }),

  refreshCatalog: (force: boolean) =>
    invoke<CatalogRefreshResult>('refresh_catalog', { force }),
  fetchModels: (input: FetchModelsInput) =>
    invoke<ModelOption[]>('fetch_models', { input }),
  testApi: (input: ConfigFormInput) => invoke<ApiTestResult>('test_api', { input }),

  validateTranslations: (customPack: boolean, customDirectory: string) =>
    invoke<number>('validate_translations', { customPack, customDirectory }),
  exportCache: (root: string, destination: string) =>
    invoke<void>('export_cache', { root, destination }),
  clearCache: (root: string) => invoke<CacheStats>('clear_cache', { root }),
  getCacheStats: (root: string) => invoke<CacheStats>('get_cache_stats', { root }),
  listBackups: (root: string) => invoke<BackupEntry[]>('list_backups', { root }),
  restoreBackup: (root: string, backupId: string) =>
    invoke<RestoreBackupResult>('restore_backup', { root, backupId }),
  exportLog: (destination: string, content: string) =>
    invoke<void>('export_log', { destination, content }),
  openDirectory: (kind: 'game' | 'data' | 'backups', root?: string) =>
    invoke<void>('open_directory', { kind, root: root ?? null }),

  checkUpdate: () => invoke<ReleaseInfo>('check_update'),
  applyUpdate: () => invoke<void>('apply_update'),

  localGetSnapshot: () => invoke<LocalModelPageSnapshot>('local_get_snapshot'),
  localDetectHardware: () => invoke<LocalModelPageSnapshot>('local_detect_hardware'),
  localRefreshCatalog: (force: boolean) =>
    invoke<LocalCatalogRefreshResult>('local_refresh_catalog', { force }),
  localSaveSettings: (settings: LocalModelSettings) =>
    invoke<LocalModelPageSnapshot>('local_save_settings', { settings }),
  localDownloadRuntime: (backend: RuntimeBackend) =>
    invoke<LocalModelPageSnapshot>('local_download_runtime', { backend }),
  localDownloadModel: (modelId: string) =>
    invoke<LocalModelPageSnapshot>('local_download_model', { modelId }),
  localCancelDownload: () => invoke<boolean>('local_cancel_download'),
  localImportGguf: (path: string, setActive: boolean) =>
    invoke<LocalModelPageSnapshot>('local_import_gguf', { path, setActive }),
  localScanExistingModels: () => invoke<ScanModelsResult>('local_scan_existing_models'),
  localRemoveModel: (modelId: string, deleteFile: boolean) =>
    invoke<LocalModelPageSnapshot>('local_remove_model', { modelId, deleteFile }),
  localStartServer: () => invoke<LocalModelPageSnapshot>('local_start_server'),
  localStopServer: () => invoke<LocalModelPageSnapshot>('local_stop_server'),
  localTestTranslation: () => invoke<ApiTestResult>('local_test_translation'),
  localClearLogs: () => invoke<LocalModelPageSnapshot>('local_clear_logs'),
  localOpenDir: (kind: 'models' | 'runtime') => invoke<void>('local_open_dir', { kind }),
  localExitApp: () => invoke<void>('local_exit_app'),
};

export function errorMessage(err: unknown): string {
  if (typeof err === 'string') return err;
  if (err instanceof Error) return err.message;
  return '操作失败，请重试。';
}
