import { invoke } from '@tauri-apps/api/core';
import type {
  ApiTestResult,
  BootstrapPayload,
  CatalogRefreshResult,
  ConfigFormInput,
  ConfigView,
  FetchModelsInput,
  InstallInput,
  InstallResult,
  LoadedGamePayload,
  ModelOption,
  ParamsView,
  ReleaseInfo,
  ThemeMode,
  ThemeState,
} from './types';

export const api = {
  bootstrap: () => invoke<BootstrapPayload>('bootstrap'),
  windowReady: () => invoke<void>('window_ready'),
  setThemeMode: (mode: ThemeMode) => invoke<ThemeState>('set_theme_mode', { mode }),
  refreshSystemTheme: () => invoke<ThemeState>('refresh_system_theme'),
  setInstallSuccessNotice: (enabled: boolean) =>
    invoke<void>('set_install_success_notice', { enabled }),
  setBusy: (busy: boolean) => invoke<void>('set_busy', { busy }),

  loadGame: (root: string) => invoke<LoadedGamePayload>('load_game', { root }),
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
  clearCache: (root: string) => invoke<void>('clear_cache', { root }),
  exportLog: (destination: string, content: string) =>
    invoke<void>('export_log', { destination, content }),
  openDirectory: (kind: 'game' | 'data' | 'backups', root?: string) =>
    invoke<void>('open_directory', { kind, root: root ?? null }),

  checkUpdate: () => invoke<ReleaseInfo>('check_update'),
  applyUpdate: () => invoke<void>('apply_update'),
};

export function errorMessage(err: unknown): string {
  if (typeof err === 'string') return err;
  if (err instanceof Error) return err.message;
  return '操作失败，请重试。';
}
