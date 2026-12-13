import { invoke } from '@tauri-apps/api/core';
import type {
  ApiTestResult,
  AutoBatchResult,
  BackupEntry,
  BootstrapPayload,
  CacheStats,
  ChunkDetail,
  CloseWindowResult,
  CommitDraftResult,
  ConfigFormInput,
  ConfigView,
  DetectEngineResult,
  DraftEntryInput,
  DroppedItem,
  ExportChunksResult,
  ExportPackOptions,
  ExportPackResult,
  FetchModelsInput,
  InstallInput,
  InstallResult,
  LoadedGamePayload,
  LocalCatalogRefreshResult,
  LocalEngineKind,
  LocalModelPageSnapshot,
  LocalModelSettings,
  MagpieExitAction,
  MagpieSetupFreeResult,
  MagpieStatus,
  ParamsView,
  ParsePreview,
  PretranslateSessionView,
  ReleaseInfo,
  RestoreBackupResult,
  RuntimeBackend,
  ScanModelsResult,
  ThemeMode,
  ThemeState,
  ValidateTranslationsResult,
} from './types';

export interface GameLibraryRow { title: string; root: string; pack: string; status: string; upgradable: boolean }

export const api = {
  gameLibrary: () => invoke<GameLibraryRow[]>('game_library'),
  upgradeLibrary: (roots: string[]) => invoke<string[]>('upgrade_library_games', { roots }),
  applyGameDefaults: (root: string) => invoke<void>('apply_game_defaults', { root }),
  setGameDefaults: (root: string | null) => invoke<void>('set_game_defaults', { root }),
  reconnectWorkspace: (previous: string, root: string) => invoke<void>('reconnect_game_workspace', { previous, root }),
  magpieStatus: (address: string) => invoke<MagpieStatus>('magpie_status', { address }),
  magpieInstallCli: () => invoke<void>('magpie_install_cli'),
  magpieSetupOpencodeFree: (address: string) =>
    invoke<MagpieSetupFreeResult>('magpie_setup_opencode_free', { address }),
  magpiePrepareEmbed: () => invoke<void>('magpie_prepare_embed'),
  magpieStartGateway: (address: string) =>
    invoke<MagpieStatus>('magpie_start_gateway', { address }),
  magpieStopGateway: () => invoke<boolean>('magpie_stop_gateway'),
  magpieShowEmbed: (bounds: { x: number; y: number; width: number; height: number }) =>
    invoke<void>('magpie_show_embed', { bounds }),
  magpieHideEmbed: () => invoke<void>('magpie_hide_embed'),
  magpieExitAction: () => invoke<MagpieExitAction>('magpie_exit_action'),
  bootstrap: () => invoke<BootstrapPayload>('bootstrap'),
  windowReady: () => invoke<void>('window_ready'),
  finishWindowClose: (stopMagpieCli?: boolean) =>
    invoke<CloseWindowResult>('finish_window_close', {
      stopMagpieCli: stopMagpieCli ?? null,
    }),
  setThemeMode: (mode: ThemeMode) => invoke<ThemeState>('set_theme_mode', { mode }),
  refreshSystemTheme: () => invoke<ThemeState>('refresh_system_theme'),
  setInstallSuccessNotice: (enabled: boolean) =>
    invoke<void>('set_install_success_notice', { enabled }),
  setBusy: (busy: boolean) => invoke<void>('set_busy', { busy }),
  cancelNetworkTask: () => invoke<boolean>('cancel_network_task'),

  loadGame: (root: string) => invoke<LoadedGamePayload>('load_game', { root }),
  resetDamagedConfig: (root: string) => invoke<LoadedGamePayload>('reset_damaged_config', { root }),
  launchGame: (root: string) => invoke<void>('launch_game', { root }),
  removeGameHistory: (root: string) =>
    invoke<string[]>('remove_game_history', { root }),
  validateFontFile: (path: string, root?: string) =>
    invoke<string>('validate_font_file', { path, root: root ?? null }),
  inspectDroppedPath: (path: string) =>
    invoke<DroppedItem>('inspect_dropped_path', { path }),
  validateTranslationDir: (directory: string) =>
    invoke<string>('validate_translation_dir', { directory }),
  restoreDefaultParams: (pack: string, customDirectory?: string) =>
    invoke<ParamsView>('restore_default_params', { pack, customDirectory }),
  saveConfig: (input: ConfigFormInput) => invoke<ConfigView>('save_config', { input }),
  installMod: (input: InstallInput) => invoke<InstallResult>('install_mod', { input }),
  uninstallMod: (root: string, removeData: boolean) =>
    invoke<LoadedGamePayload>('uninstall_mod', { root, removeData }),

  fetchModels: (input: FetchModelsInput) =>
    invoke<string[]>('fetch_models', { input }),
  testApi: (input: ConfigFormInput) => invoke<ApiTestResult>('test_api', { input }),

  validateTranslations: (pack: string, customDirectory: string, protectedNames: string) =>
    invoke<ValidateTranslationsResult>('validate_translations', { pack, customDirectory, protectedNames }),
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
  localUseExternalLlama: (path: string) =>
    invoke<LocalModelPageSnapshot>('local_use_external_llama', { path }),
  localClearExternalLlama: () =>
    invoke<LocalModelPageSnapshot>('local_clear_external_llama'),
  localUseExternalEngine: (engine: LocalEngineKind, path: string, pythonPath?: string | null) =>
    invoke<LocalModelPageSnapshot>('local_use_external_engine', {
      engine,
      path,
      pythonPath: pythonPath ?? null,
    }),
  localClearExternalEngine: (engine: LocalEngineKind) =>
    invoke<LocalModelPageSnapshot>('local_clear_external_engine', { engine }),
  localAutoDetectEngine: (engine: LocalEngineKind) =>
    invoke<DetectEngineResult>('local_auto_detect_engine', { engine }),
  localImportGguf: (path: string, setActive: boolean) =>
    invoke<LocalModelPageSnapshot>('local_import_gguf', { path, setActive }),
  localImportModel: (path: string, kindHint: string | null, setActive: boolean) =>
    invoke<LocalModelPageSnapshot>('local_import_model', { path, kindHint, setActive }),
  localScanExistingModels: () => invoke<ScanModelsResult>('local_scan_existing_models'),
  localRemoveModel: (modelId: string, deleteFile: boolean) =>
    invoke<LocalModelPageSnapshot>('local_remove_model', { modelId, deleteFile }),
  localStartServer: () => invoke<LocalModelPageSnapshot>('local_start_server'),
  localStopServer: () => invoke<LocalModelPageSnapshot>('local_stop_server'),
  localTestTranslation: () => invoke<ApiTestResult>('local_test_translation'),
  localClearLogs: () => invoke<LocalModelPageSnapshot>('local_clear_logs'),
  localOpenDir: (kind: 'models' | 'runtime') => invoke<void>('local_open_dir', { kind }),
  localExitApp: (stopMagpieCli?: boolean) =>
    invoke<void>('local_exit_app', {
      stopMagpieCli: stopMagpieCli ?? null,
    }),

  pretranslateGetSession: (root: string) =>
    invoke<PretranslateSessionView>('pretranslate_get_session', { root }),
  pretranslateExtract: (
    root: string,
    includeAlreadyTranslated: boolean,
    chunkSize: number
  ) =>
    invoke<PretranslateSessionView>('pretranslate_extract', {
      root,
      includeAlreadyTranslated,
      chunkSize,
    }),
  pretranslateImportQueueFile: (root: string, filePath: string, chunkSize: number) =>
    invoke<PretranslateSessionView>('pretranslate_import_queue_file', {
      root,
      filePath,
      chunkSize,
    }),
  pretranslateImportGameCacheQueue: (root: string, chunkSize: number) =>
    invoke<PretranslateSessionView>('pretranslate_import_game_cache_queue', {
      root,
      chunkSize,
    }),
  pretranslateSetChunkSize: (root: string, chunkSize: number) =>
    invoke<PretranslateSessionView>('pretranslate_set_chunk_size', { root, chunkSize }),
  pretranslateResetSession: (root: string, clearDraft: boolean) =>
    invoke<PretranslateSessionView>('pretranslate_reset_session', { root, clearDraft }),
  pretranslateGetChunkDetail: (root: string, chunkIndex: number) =>
    invoke<ChunkDetail>('pretranslate_get_chunk_detail', { root, chunkIndex }),
  pretranslateBuildPrompt: (
    root: string,
    chunkIndex: number,
    onlyIndices: number[] | null,
    onlyUntranslated: boolean
  ) =>
    invoke<string>('pretranslate_build_prompt', {
      root,
      chunkIndex,
      onlyIndices,
      onlyUntranslated,
    }),
  pretranslateExportChunks: (
    root: string,
    outputDir: string,
    chunkIndex: number | null,
    format: 'txt' | 'json'
  ) =>
    invoke<ExportChunksResult>('pretranslate_export_chunks', {
      root,
      outputDir,
      chunkIndex,
      format,
    }),
  pretranslatePreviewImport: (root: string, chunkIndex: number, rawText: string) =>
    invoke<ParsePreview>('pretranslate_preview_import', { root, chunkIndex, rawText }),
  pretranslatePreviewImportFile: (root: string, chunkIndex: number, filePath: string) =>
    invoke<ParsePreview>('pretranslate_preview_import_file', {
      root,
      chunkIndex,
      filePath,
    }),
  pretranslateCommitDraft: (root: string, entries: DraftEntryInput[], queueId: string) =>
    invoke<CommitDraftResult>('pretranslate_commit_draft', { root, entries, queueId }),
  pretranslateExportPack: (root: string, options: ExportPackOptions) =>
    invoke<ExportPackResult>('pretranslate_export_pack', { root, options }),
  pretranslateAutoBatch: (
    root: string,
    form: ConfigFormInput,
    onlyChunkIndex: number | null
  ) =>
    invoke<AutoBatchResult>('pretranslate_auto_batch', {
      root,
      form,
      onlyChunkIndex,
    }),
  pretranslateCancelAutoBatch: () => invoke<boolean>('pretranslate_cancel_auto_batch'),
  pretranslateReadSkill: () => invoke<string>('pretranslate_read_skill'),
  pretranslateExportSkill: (targetDir: string) =>
    invoke<string>('pretranslate_export_skill', { targetDir }),
  pretranslateOpenDir: (path: string) => invoke<void>('pretranslate_open_dir', { path }),
};

export function errorMessage(err: unknown): string {
  if (typeof err === 'string') return err;
  if (err instanceof Error) return err.message;
  return '操作失败，请重试。';
}
