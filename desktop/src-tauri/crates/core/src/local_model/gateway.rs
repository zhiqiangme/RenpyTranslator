use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::net::TcpListener as StdTcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle as StdJoinHandle;
use std::time::{Duration, Instant};

use chrono::Local;
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::task::JoinHandle as TokioJoinHandle;

use crate::{CoreError, CoreResult};

use super::catalog::LocalModelCatalog;
use super::download::inspect_runtime;
use super::external::{
    describe_external_basalt, describe_external_strata, has_cached_python_probe,
    locate_basalt_installation, locate_strata_installation, spawn_without_error_dialogs,
    validate_windows_executable,
};
use super::job_object::{ChildJobObject, is_pid_alive_with_time, process_creation_time};
use super::{
    LOCAL_MODEL_ID, LocalEngineKind, LocalModelFormat, LocalModelSettings, PresetModelPaths,
    RuntimeBackend, should_disable_thinking_by_name, validate_basalt_config, validate_basalt_file,
    validate_gguf_file, read_strata_profile,
};

const MAX_LOG_ENTRIES: usize = 400;
const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;
const MAX_HTTP_BODY_BYTES: usize = 4 * 1024 * 1024;
const SERVER_STARTUP_TIMEOUT_SECS: u64 = 90;
/// Basalt / Strata 常加载数十 GB 的 MoE 权重到显存与内存，冷启动放宽至 5 分钟。
const MOE_STARTUP_TIMEOUT_SECS: u64 = 300;
/// 客户端等候两段连续操作（冷启动、首批推理），另留 30 秒给进程探测和 HTTP 开销。
pub(crate) const MANAGED_CHAT_TIMEOUT_SECS: u64 = 2 * MOE_STARTUP_TIMEOUT_SECS + 30;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalLogEntry {
    pub id: u64,
    pub time: String,
    /// info / success / warning / error
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalRuntimeSnapshot {
    /// disabled / standby / starting / running / error
    pub phase: String,
    #[serde(default)]
    pub active_engine: LocalEngineKind,
    pub gateway_listening: bool,
    pub gateway_port: u16,
    pub loaded_model_id: String,
    pub loaded_model_name: String,
    pub loaded_model_path: String,
    pub active_game_pids: Vec<u32>,
    pub exit_unload_countdown_secs: Option<u64>,
    pub idle_unload_countdown_secs: Option<u64>,
    pub last_error: String,
    pub total_requests: u64,
    pub last_latency_ms: Option<u64>,
    pub last_tokens_per_sec: Option<f64>,
}

struct ActiveModelSpec {
    client: reqwest::Client,
    id: String,
    name: String,
    path: PathBuf,
    format: LocalModelFormat,
    api_model_name: String,
    lazy_config: bool,
    disable_thinking: bool,
}

struct RunningChild {
    client: reqwest::Client,
    child: Child,
    engine: LocalEngineKind,
    internal_port: u16,
    disable_thinking: bool,
    upstream_model_id: String,
    preserve_upstream_sampling: bool,
    _job: Option<ChildJobObject>,
    stdout_reader: Option<StdJoinHandle<()>>,
    stderr_reader: Option<StdJoinHandle<()>>,
}

struct ReadyEngine {
    client: reqwest::Client,
    engine: LocalEngineKind,
    internal_port: u16,
    disable_thinking: bool,
    upstream_model_id: String,
    preserve_upstream_sampling: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AutoUnloadKind {
    GameExit,
    Idle,
}

struct GatewayInner {
    settings: LocalModelSettings,
    catalog: LocalModelCatalog,
    phase: String,
    gateway_listening: bool,
    gateway_port: u16,
    loaded_model_id: String,
    loaded_model_name: String,
    loaded_model_path: String,
    /// 记录活跃游戏 PID 及其进程创建时间（防止 Windows PID 复用导致误判游戏仍存活）。
    tracked_game_pids: HashMap<u32, Option<u64>>,
    /// 记录已退出所有游戏的时间点，用于“退出游戏 N 秒后释放显存”倒计时。
    game_exited_at: Option<Instant>,
    /// 记录最后一次加载模型或处理翻译请求的时间点，用于长时无请求休眠。
    last_activity_at: Instant,
    in_flight_requests: usize,
    last_error: String,
    total_requests: u64,
    last_latency_ms: Option<u64>,
    last_tokens_per_sec: Option<f64>,
    logs: VecDeque<LocalLogEntry>,
    next_log_id: u64,
    last_stderr_diag: String,
}

pub type StatusCallback = Arc<dyn Fn(LocalRuntimeSnapshot) + Send + Sync>;

/// 本机模型托管核心：
/// - 在 127.0.0.1:<port> 暴露极轻量 OpenAI 兼容网关（待机时 0 显存）
/// - 收到游戏翻译请求时按需自动唤醒 llama-server.exe
/// - 追踪游戏进程 PID，退出游戏后按设定秒数（默认 60 秒）自动卸载显存与内存
/// - 长时间无翻译请求时按设定分钟数（默认 30 分钟）自动休眠，下次请求自动唤醒
///
/// 全局锁序约定（严禁逆序加锁）：`lifecycle_lock` -> `inner` -> `child`。
pub struct LocalModelManager {
    default_models_dir: PathBuf,
    inner: Mutex<GatewayInner>,
    child: Mutex<Option<RunningChild>>,
    // 仅重新导入当前模型时等待已发出的推理请求。先取得使用权，再取得 lifecycle_lock。
    model_use: tokio::sync::RwLock<()>,
    lifecycle_lock: AsyncMutex<()>,
    gateway_stop: Mutex<Option<watch::Sender<bool>>>,
    gateway_tasks: Mutex<Vec<TokioJoinHandle<()>>>,
    on_status: Mutex<Option<StatusCallback>>,
    generation: AtomicU64,
    shutting_down: AtomicBool,
}

impl LocalModelManager {
    pub fn new(
        settings: LocalModelSettings,
        catalog: LocalModelCatalog,
        default_models_dir: PathBuf,
    ) -> Arc<Self> {
        let port = settings.port;
        Arc::new(Self {
            default_models_dir,
            inner: Mutex::new(GatewayInner {
                settings,
                catalog,
                phase: "disabled".to_string(),
                gateway_listening: false,
                gateway_port: port,
                loaded_model_id: String::new(),
                loaded_model_name: String::new(),
                loaded_model_path: String::new(),
                tracked_game_pids: HashMap::new(),
                game_exited_at: None,
                last_activity_at: Instant::now(),
                in_flight_requests: 0,
                last_error: String::new(),
                total_requests: 0,
                last_latency_ms: None,
                last_tokens_per_sec: None,
                logs: VecDeque::with_capacity(MAX_LOG_ENTRIES),
                next_log_id: 1,
                last_stderr_diag: String::new(),
            }),
            child: Mutex::new(None),
            model_use: tokio::sync::RwLock::new(()),
            lifecycle_lock: AsyncMutex::new(()),
            gateway_stop: Mutex::new(None),
            gateway_tasks: Mutex::new(Vec::new()),
            on_status: Mutex::new(None),
            generation: AtomicU64::new(1),
            shutting_down: AtomicBool::new(false),
        })
    }

    pub fn set_status_callback(&self, cb: StatusCallback) {
        if let Ok(mut guard) = self.on_status.lock() {
            *guard = Some(cb);
        }
    }

    pub fn snapshot(&self) -> LocalRuntimeSnapshot {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        build_snapshot(&guard)
    }

    pub fn recent_logs(&self) -> Vec<LocalLogEntry> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.logs.iter().cloned().collect()
    }

    pub fn clear_logs(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.logs.clear();
        }
    }

    pub fn update_catalog(&self, catalog: LocalModelCatalog) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.catalog = catalog;
        }
    }

    pub fn current_settings(&self) -> LocalModelSettings {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .settings
            .clone()
    }

    pub fn push_log(&self, level: &str, message: impl Into<String>) {
        let msg = message.into();
        let snap = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            push_log_locked(&mut guard, level, msg);
            build_snapshot(&guard)
        };
        self.emit_status(snap);
    }

    fn emit_status(&self, snapshot: LocalRuntimeSnapshot) {
        let cb = self.on_status.lock().ok().and_then(|g| g.clone());
        if let Some(callback) = cb {
            callback(snapshot);
        }
    }

    /// 应用最新本地模型设置：按需启停本地网关，若模型/后端/关键运行参数变化则卸载旧实例等待下次加载。
    pub async fn apply_settings(
        self: &Arc<Self>,
        next: LocalModelSettings,
    ) -> CoreResult<LocalRuntimeSnapshot> {
        self.apply_settings_after_import(next, None).await
    }

    /// 同路径配置可在 ID 和展示信息均未变化时改动推理参数，显式导入应重新加载。
    pub async fn apply_settings_after_import(
        self: &Arc<Self>,
        next: LocalModelSettings,
        imported_id: Option<&str>,
    ) -> CoreResult<LocalRuntimeSnapshot> {
        let reload = imported_id.is_some_and(|id| !id.is_empty() && id == next.active_model_id);
        let _exclusive = if reload { Some(self.model_use.write().await) } else { None };
        let _guard = self.lifecycle_lock.lock().await;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Ok(self.snapshot());
        }
        let (prev, was_listening) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (inner.settings.clone(), inner.gateway_listening)
        };

        if !next.enabled {
            {
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.settings = next.clone();
                inner.gateway_port = next.port;
            }
            self.stop_child_locked("已关闭本地模型托管，正在释放显存与内存。");
            self.stop_gateway_listener_async().await;
            let snap = {
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.phase = "disabled".to_string();
                inner.gateway_listening = false;
                inner.tracked_game_pids.clear();
                inner.game_exited_at = None;
                inner.last_error.clear();
                build_snapshot(&inner)
            };
            self.emit_status(snap.clone());
            return Ok(snap);
        }

        // 先尝试绑定新端口，绑定失败时保留旧监听与旧配置，避免状态分裂。
        if !was_listening || prev.port != next.port {
            let listener = match self.bind_gateway_listener(next.port).await {
                Ok(l) => l,
                Err(err) => {
                    let snap = {
                        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                        let msg = err.explain();
                        if !was_listening {
                            inner.phase = "error".to_string();
                        }
                        inner.last_error = msg.clone();
                        push_log_locked(&mut inner, "error", msg);
                        build_snapshot(&inner)
                    };
                    self.emit_status(snap);
                    return Err(err);
                }
            };

            self.stop_gateway_listener_async().await;
            {
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                inner.settings = next.clone();
                inner.gateway_port = next.port;
            }
            self.activate_gateway_listener_locked(listener, next.port);
        } else {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.settings = next.clone();
            inner.gateway_port = next.port;
        }

        let engine_config_changed = reload || prev.engine != next.engine
            || prev.active_model_id != next.active_model_id
            || prev.backend != next.backend
            || prev.ctx_size != next.ctx_size
            || prev.gpu_layers != next.gpu_layers
            || prev.disable_thinking != next.disable_thinking
            || prev.custom_server_path != next.custom_server_path
            || prev.basalt_server_path != next.basalt_server_path
            || prev.basalt_python_path != next.basalt_python_path
            || prev.basalt_kv_cache != next.basalt_kv_cache
            || prev.strata_server_path != next.strata_server_path
            || prev.strata_python_path != next.strata_python_path
            || prev.models_dir != next.models_dir
            || prev.runtime_dir != next.runtime_dir;

        if engine_config_changed && self.has_running_child() {
            self.stop_child_locked("模型或运行参数已调整，已卸载旧实例（下次请求将按新配置加载）。");
        }

        let snap = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if engine_config_changed && inner.phase == "error" {
                // 用户切换引擎、模型或修复路径后清除旧异常态，避免界面残留上一引擎的红字报错。
                inner.last_error.clear();
                inner.last_stderr_diag.clear();
                if !self.has_running_child() {
                    inner.phase = "standby".to_string();
                }
            } else if !self.has_running_child() && inner.phase != "error" {
                inner.phase = "standby".to_string();
            }
            build_snapshot(&inner)
        };
        self.emit_status(snap.clone());
        Ok(snap)
    }

    /// 立即把当前选中的模型加载到显存/内存（供“立即启动”或测试前预热）。
    pub async fn start_model(self: &Arc<Self>) -> CoreResult<LocalRuntimeSnapshot> {
        let _guard = self.lifecycle_lock.lock().await;
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(CoreError::user("管理器正在退出，无法启动本地模型。"));
        }
        let (enabled, port, listening) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (
                inner.settings.enabled,
                inner.settings.port,
                inner.gateway_listening,
            )
        };
        if !enabled {
            return Err(CoreError::user("请先开启「启用本机模型托管」开关。"));
        }
        if !listening {
            let listener = match self.bind_gateway_listener(port).await {
                Ok(l) => l,
                Err(err) => {
                    self.record_error(&err.explain());
                    return Err(err);
                }
            };
            self.activate_gateway_listener_locked(listener, port);
        }
        self.ensure_child_ready_locked().await?;
        Ok(self.snapshot())
    }

    /// 主动停止 llama-server 释放显存与内存（保留磁盘模型与本地网关待机）。
    pub async fn unload_model(
        self: &Arc<Self>,
        reason: &str,
    ) -> CoreResult<LocalRuntimeSnapshot> {
        let _guard = self.lifecycle_lock.lock().await;
        self.stop_child_locked(reason);
        let snap = self.snapshot();
        self.emit_status(snap.clone());
        Ok(snap)
    }

    /// 看门狗专用条件卸载：持有 lifecycle_lock 后二次核对在途请求与超时条件，防止杀掉刚启动或正在推理的模型。
    async fn unload_if_still_idle(self: &Arc<Self>, kind: AutoUnloadKind, reason: &str) {
        let _guard = self.lifecycle_lock.lock().await;
        let still_eligible = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if inner.in_flight_requests > 0 || inner.phase != "running" || !self.has_running_child()
            {
                false
            } else {
                match kind {
                    AutoUnloadKind::GameExit => {
                        inner.settings.unload_after_game_exit_enabled
                            && inner.tracked_game_pids.is_empty()
                            && inner.game_exited_at.is_some_and(|t| {
                                t.elapsed()
                                    >= Duration::from_secs(inner.settings.unload_after_game_exit_secs)
                            })
                    }
                    AutoUnloadKind::Idle => {
                        inner.settings.idle_unload_enabled
                            && inner.last_activity_at.elapsed()
                                >= Duration::from_secs(inner.settings.idle_unload_minutes * 60)
                    }
                }
            }
        };
        if still_eligible {
            self.stop_child_locked(reason);
            self.emit_status(self.snapshot());
        }
    }

    pub fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::SeqCst)
    }

    /// 退出管理器或执行应用内更新前调用：置关闭标志并彻底终止 llama-server 与本地网关。
    pub fn shutdown_sync(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        self.stop_child_locked("管理器正在退出，已停止本地模型并释放显存。");
        let handles = self.stop_gateway_listener_locked();
        for h in handles {
            h.abort();
        }
        if let Ok(mut inner) = self.inner.lock() {
            inner.phase = "disabled".to_string();
            inner.gateway_listening = false;
            inner.tracked_game_pids.clear();
            inner.game_exited_at = None;
        }
    }

    fn has_running_child(&self) -> bool {
        let mut guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref mut running) = *guard {
            if let Ok(Some(_)) = running.child.try_wait() {
                *guard = None;
                return false;
            }
            return true;
        }
        false
    }

    fn stop_gateway_listener_locked(&self) -> Vec<TokioJoinHandle<()>> {
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut guard) = self.gateway_stop.lock()
            && let Some(tx) = guard.take()
        {
            let _ = tx.send(true);
        }
        let handles = self
            .gateway_tasks
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default();
        if let Ok(mut inner) = self.inner.lock() {
            inner.gateway_listening = false;
        }
        handles
    }

    async fn stop_gateway_listener_async(&self) {
        let handles = self.stop_gateway_listener_locked();
        for h in handles {
            if tokio::time::timeout(Duration::from_millis(500), h).await.is_err() {
                // 超时不再阻塞关闭流程
            }
        }
    }

    async fn bind_gateway_listener(&self, port: u16) -> CoreResult<TcpListener> {
        let addr = format!("127.0.0.1:{port}");
        TcpListener::bind(&addr).await.map_err(|err| {
            CoreError::user(format!(
                "本地模型端口 {port} 已被其他程序占用，请在设置中更换端口。（{err}）"
            ))
        })
    }

    fn activate_gateway_listener_locked(self: &Arc<Self>, listener: TcpListener, port: u16) {
        let (stop_tx, stop_rx) = watch::channel(false);
        if let Ok(mut guard) = self.gateway_stop.lock() {
            *guard = Some(stop_tx);
        }

        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.gateway_listening = true;
            inner.gateway_port = port;
            inner.last_error.clear();
            if !self.has_running_child() {
                inner.phase = "standby".to_string();
            }
            push_log_locked(
                &mut inner,
                "success",
                format!("本地网关已就绪：http://127.0.0.1:{port}/v1（待机不占显存，游戏请求时自动唤醒）"),
            );
        }

        // 使用 Weak<LocalModelManager> 打破 Arc 循环引用，确保管理器在释放时可正确触发 Drop。
        let mgr_weak: Weak<Self> = Arc::downgrade(self);
        let mut accept_stop = stop_rx.clone();
        let accept_task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    changed = accept_stop.changed() => {
                        if changed.is_err() || *accept_stop.borrow() {
                            break;
                        }
                    }
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((stream, _peer)) => {
                                let Some(conn_mgr) = mgr_weak.upgrade() else {
                                    break;
                                };
                                tokio::spawn(async move {
                                    handle_http_connection(conn_mgr, stream).await;
                                });
                            }
                            Err(_) => {
                                tokio::time::sleep(Duration::from_millis(50)).await;
                            }
                        }
                    }
                }
            }
        });

        // 启动 2 秒周期的进程与空闲自动卸载看门狗
        let wd_weak: Weak<Self> = Arc::downgrade(self);
        let mut wd_stop = stop_rx;
        let wd_task = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(2));
            loop {
                tokio::select! {
                    changed = wd_stop.changed() => {
                        if changed.is_err() || *wd_stop.borrow() {
                            break;
                        }
                    }
                    _ = ticker.tick() => {
                        let Some(wd_mgr) = wd_weak.upgrade() else {
                            break;
                        };
                        if wd_mgr.generation.load(Ordering::SeqCst) != generation {
                            break;
                        }
                        wd_mgr.watchdog_tick().await;
                    }
                }
            }
        });

        if let Ok(mut tasks) = self.gateway_tasks.lock() {
            tasks.push(accept_task);
            tasks.push(wd_task);
        }
    }

    async fn watchdog_tick(self: &Arc<Self>) {
        // 先检查子进程是否异常退出（启动阶段由 spawn_and_wait_llama_server 独占管理，看门狗不插手）。
        let is_starting = self
            .inner
            .lock()
            .map(|g| g.phase == "starting")
            .unwrap_or(false);
        if is_starting {
            return;
        }

        let child_exited = {
            let mut c_guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref mut running) = *c_guard {
                if let Ok(Some(status)) = running.child.try_wait() {
                    let exited_child = c_guard.take();
                    Some((status.code(), exited_child.and_then(|r| r.stderr_reader)))
                } else {
                    None
                }
            } else {
                None
            }
        };

        if let Some((code, stderr_reader)) = child_exited {
            if let Some(handle) = stderr_reader {
                let _ = handle.join();
            }
            let snap = {
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                let diag = if inner.last_stderr_diag.is_empty() {
                    format!("本地推理引擎意外退出（退出码 {:?}）。", code)
                } else {
                    inner.last_stderr_diag.clone()
                };
                inner.phase = "error".to_string();
                inner.last_error = diag.clone();
                inner.loaded_model_id.clear();
                inner.loaded_model_name.clear();
                inner.loaded_model_path.clear();
                push_log_locked(&mut inner, "error", diag);
                build_snapshot(&inner)
            };
            self.emit_status(snap);
            return;
        }

        let (unload_trigger, should_emit) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let mut changed = false;

            // 清理已经退出的游戏 PID（校验进程创建时间防止 PID 复用误判）
            if !inner.tracked_game_pids.is_empty() {
                let before = inner.tracked_game_pids.len();
                inner
                    .tracked_game_pids
                    .retain(|&pid, ct| is_pid_alive_with_time(pid, *ct));
                if inner.tracked_game_pids.len() != before {
                    changed = true;
                    if inner.tracked_game_pids.is_empty() {
                        inner.game_exited_at = Some(Instant::now());
                        if inner.settings.unload_after_game_exit_enabled && self.has_running_child()
                        {
                            let exit_secs = inner.settings.unload_after_game_exit_secs;
                            push_log_locked(
                                &mut inner,
                                "info",
                                format!(
                                    "检测到游戏已退出，将在 {exit_secs} 秒后自动卸载本地模型释放显存与内存。"
                                ),
                            );
                        }
                    }
                }
            }

            let running = self.has_running_child();
            let mut trigger: Option<(AutoUnloadKind, String)> = None;

            if running && inner.phase == "running" && inner.in_flight_requests == 0 {
                // 规则 1：退出游戏后等待设定秒数（默认 60 秒）自动释放显存/内存
                if inner.settings.unload_after_game_exit_enabled
                    && inner.tracked_game_pids.is_empty()
                    && let Some(exited_at) = inner.game_exited_at
                {
                    let target = Duration::from_secs(inner.settings.unload_after_game_exit_secs);
                    if exited_at.elapsed() >= target {
                        trigger = Some((
                            AutoUnloadKind::GameExit,
                            format!(
                                "游戏已退出满 {} 秒，已自动释放显存与内存（磁盘模型保留，下次开游戏将自动唤醒）。",
                                inner.settings.unload_after_game_exit_secs
                            ),
                        ));
                    } else {
                        changed = true; // 推送倒计时更新
                    }
                }

                // 规则 2：长时间无翻译请求兜底休眠（默认 30 分钟，可开关及自定义分钟数）
                if trigger.is_none() && inner.settings.idle_unload_enabled {
                    let idle_limit = Duration::from_secs(inner.settings.idle_unload_minutes * 60);
                    if inner.last_activity_at.elapsed() >= idle_limit {
                        trigger = Some((
                            AutoUnloadKind::Idle,
                            format!(
                                "连续 {} 分钟无翻译请求，已自动休眠释放显存与内存（收到新请求将自动唤醒）。",
                                inner.settings.idle_unload_minutes
                            ),
                        ));
                    }
                }
            }

            (trigger, changed)
        };

        if let Some((kind, reason)) = unload_trigger {
            self.unload_if_still_idle(kind, &reason).await;
        } else if should_emit {
            self.emit_status(self.snapshot());
        }
    }

    fn resolve_active_model(&self) -> CoreResult<ActiveModelSpec> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let engine = inner.settings.engine;
        let active_id = inner.settings.active_model_id.trim();
        if active_id.is_empty() {
            let hint = match engine {
                LocalEngineKind::LlamaCpp => {
                    "尚未选择本地模型，请先在「本地模型」页面下载或选择一个 GGUF 模型。"
                }
                LocalEngineKind::Basalt => {
                    "尚未选择 Basalt 模型，请先在「本地模型」页面导入或扫描 .basalt 模型包或 basalt_config.json。"
                }
                LocalEngineKind::Strata => {
                    "尚未选择 Strata Profile，请先在「本地模型」页面导入或扫描 strata-*.json 配置文件。"
                }
            };
            return Err(CoreError::user(hint));
        }

        if let Some(preset) = inner.catalog.models.iter().find(|m| m.id == active_id) {
            if engine != LocalEngineKind::LlamaCpp {
                return Err(CoreError::user(format!(
                    "当前引擎为 {}，内置推荐 GGUF 模型仅适用于 llama.cpp；请选择对应的模型或切换引擎。",
                    engine.short_name()
                )));
            }
            let files = PresetModelPaths::new(
                &inner.settings.models_root(),
                &self.default_models_dir,
                &preset.filename,
            );
            let path = files.model_path();
            if !path.is_file() {
                return Err(CoreError::user(format!(
                    "所选模型「{}」尚未下载，请先点击下载。",
                    preset.name
                )));
            }
            super::download::validate_preset_model(path, preset)?;
            return Ok(ActiveModelSpec {
                client: upstream_client(None)?,
                id: preset.id.clone(),
                name: preset.name.clone(),
                path: path.to_path_buf(),
                format: LocalModelFormat::Gguf,
                api_model_name: String::new(),
                lazy_config: false,
                disable_thinking: inner.settings.disable_thinking && preset.disable_thinking,
            });
        }

        if let Some(custom) = inner.settings.custom_models.iter().find(|m| m.id == active_id) {
            if custom.format.engine() != engine {
                return Err(CoreError::user(format!(
                    "当前引擎为 {}，但所选条目「{}」属于 {}（{}），请切换对应引擎或重新选择兼容模型。",
                    engine.short_name(),
                    custom.name,
                    custom.format.engine().short_name(),
                    custom.format.label()
                )));
            }
            let path = PathBuf::from(&custom.path);
            let mut authorization = None;
            let (api_model_name, lazy_config, model_supports_disable_thinking) = match custom.format {
                LocalModelFormat::Gguf => {
                    validate_gguf_file(&path)?;
                    (String::new(), false, custom.disable_thinking)
                }
                LocalModelFormat::BasaltPack => {
                    validate_basalt_file(&path)?;
                    let fallback = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&custom.name)
                        .to_string();
                    let name = if custom.api_model_name.trim().is_empty() {
                        fallback
                    } else {
                        custom.api_model_name.trim().to_string()
                    };
                    let think = custom.disable_thinking
                        || should_disable_thinking_by_name(&custom.name)
                        || should_disable_thinking_by_name(&custom.path);
                    (name, false, think)
                }
                LocalModelFormat::BasaltConfig => {
                    let info = validate_basalt_config(&path)?;
                    // 优先采用实时解析出的 primary_model_name，避免用户修改 basalt_config.json 后仍沿用旧缓存名。
                    let name = if info.primary_model_name.trim().is_empty() {
                        custom.api_model_name.trim().to_string()
                    } else {
                        info.primary_model_name.clone()
                    };
                    let think = custom.disable_thinking || info.should_disable_thinking();
                    (name, info.lazy, think)
                }
                LocalModelFormat::StrataProfile => {
                    let (info, profile) = read_strata_profile(&path)?;
                    authorization = strata_authorization(&profile, std::env::var("STRATA_API_KEY").ok().as_deref())?;
                    let name = if info.model_name.trim().is_empty() {
                        custom.api_model_name.trim().to_string()
                    } else {
                        info.model_name.clone()
                    };
                    let think = custom.disable_thinking || info.should_disable_thinking();
                    (name, profile["lazy_load"].as_bool() == Some(true), think)
                }
            };
            return Ok(ActiveModelSpec {
                client: upstream_client(authorization)?,
                id: custom.id.clone(),
                name: custom.name.clone(),
                path,
                format: custom.format,
                api_model_name,
                lazy_config,
                disable_thinking: inner.settings.disable_thinking && model_supports_disable_thinking,
            });
        }

        Err(CoreError::user(
            "当前选中的本地模型已不存在，请重新选择可用模型。",
        ))
    }

    async fn ensure_child_ready_locked(self: &Arc<Self>) -> CoreResult<ReadyEngine> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(CoreError::user("管理器正在退出，已取消本地模型加载。"));
        }
        let (settings, mut runtime_status) = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if !inner.settings.enabled {
                return Err(CoreError::user("本地模型托管已关闭。"));
            }
            let rt = inspect_runtime(&inner.settings);
            (inner.settings.clone(), rt)
        };

        {
            let mut c_guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref mut running) = *c_guard {
                if running.child.try_wait().ok().flatten().is_none() {
                    return Ok(ReadyEngine {
                        client: running.client.clone(),
                        engine: running.engine,
                        internal_port: running.internal_port,
                        disable_thinking: running.disable_thinking,
                        upstream_model_id: running.upstream_model_id.clone(),
                        preserve_upstream_sampling: running.preserve_upstream_sampling,
                    });
                }
                *c_guard = None;
            }
        }

        let spec = self.resolve_active_model()?;

        if !runtime_status.installed {
            let msg = match settings.engine {
                LocalEngineKind::LlamaCpp => {
                    if runtime_status.is_custom_path {
                        format!(
                            "已指定的 llama-server.exe 不存在或不可用：{}。请在「本地模型」页重新选择 llama.cpp 文件夹，或改用软件托管引擎。",
                            runtime_status.server_path
                        )
                    } else {
                        format!(
                            "尚未安装 {} 推理引擎（llama-server.exe），请先在「本地模型」页点击下载引擎，或选择已有 llama.cpp 文件夹。",
                            settings.backend.display_name()
                        )
                    }
                }
                LocalEngineKind::Basalt => {
                    if settings.basalt_server_path.trim().is_empty() {
                        "尚未配置本机 Basalt 目录：请在「本地模型」页选择已有的 Basalt 文件夹（含 bin\\basalt.exe 与 serve\\server.py）。".to_string()
                    } else {
                        format!(
                            "已配置的 Basalt 路径无效或缺少组件：{}。请重新选择 Basalt 文件夹。",
                            settings.basalt_server_path
                        )
                    }
                }
                LocalEngineKind::Strata => {
                    if settings.strata_server_path.trim().is_empty() {
                        "尚未配置本机 Strata 目录：请在「本地模型」页选择已有的 Strata 文件夹（含 terminal\\serve\\server.py）。".to_string()
                    } else {
                        format!(
                            "已配置的 Strata 路径无效或缺少组件：{}。请重新选择 Strata 文件夹。",
                            settings.strata_server_path
                        )
                    }
                }
            };
            self.record_error(&msg);
            return Err(CoreError::user(msg));
        }

        if matches!(settings.engine, LocalEngineKind::Basalt | LocalEngineKind::Strata) {
            // 若当前进程尚未实测过该 Python，或上次探测未通过（用户可能已在终端补装依赖），启动前执行一次真实探测。
            let needs_probe = !runtime_status.python_ready
                || (!runtime_status.python_path.is_empty()
                    && !has_cached_python_probe(
                        settings.engine,
                        Path::new(&runtime_status.python_path),
                    ));
            if needs_probe {
                let engine_kind = settings.engine;
                let server_path = match engine_kind {
                    LocalEngineKind::Basalt => settings.basalt_server_path.clone(),
                    LocalEngineKind::Strata => settings.strata_server_path.clone(),
                    LocalEngineKind::LlamaCpp => String::new(),
                };
                let py_override = match engine_kind {
                    LocalEngineKind::Basalt => settings.basalt_python_path.clone(),
                    LocalEngineKind::Strata => settings.strata_python_path.clone(),
                    LocalEngineKind::LlamaCpp => String::new(),
                };
                let probed = tokio::task::spawn_blocking(move || match engine_kind {
                    LocalEngineKind::Basalt => {
                        describe_external_basalt(Path::new(&server_path), &py_override, true)
                            .map(|info| (info.python_path, info.python_ready, info.python_note))
                    }
                    LocalEngineKind::Strata => {
                        describe_external_strata(Path::new(&server_path), &py_override, true)
                            .map(|info| (info.python_path, info.python_ready, info.python_note))
                    }
                    LocalEngineKind::LlamaCpp => Ok((String::new(), true, String::new())),
                })
                .await;
                if let Ok(Ok((py_path, py_ready, py_note))) = probed {
                    runtime_status.python_path = py_path;
                    runtime_status.python_ready = py_ready;
                    runtime_status.python_note = py_note;
                }
            }
        }

        if matches!(settings.engine, LocalEngineKind::Basalt | LocalEngineKind::Strata)
            && !runtime_status.python_ready
        {
            let msg = if runtime_status.python_note.trim().is_empty() {
                format!(
                    "未检测到 {} 所需的 Python 运行环境，请先配置好 .venv 或指定 python.exe 路径。",
                    settings.engine.short_name()
                )
            } else {
                format!("{} Python 环境未就绪：{}", settings.engine.short_name(), runtime_status.python_note)
            };
            self.record_error(&msg);
            return Err(CoreError::user(msg));
        }

        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.phase = "starting".to_string();
            inner.last_activity_at = Instant::now();
            inner.game_exited_at = None;
            inner.last_error.clear();
            inner.last_stderr_diag.clear();
            let engine_desc = match settings.engine {
                LocalEngineKind::LlamaCpp => {
                    format!("llama.cpp · {}", settings.backend.display_name())
                }
                LocalEngineKind::Basalt => "Basalt".to_string(),
                LocalEngineKind::Strata => "Strata".to_string(),
            };
            push_log_locked(
                &mut inner,
                "info",
                format!("正在加载本地模型「{}」（{engine_desc}）…", spec.name),
            );
        }
        self.emit_status(self.snapshot());

        let result: CoreResult<(u16, String)> = match settings.engine {
            LocalEngineKind::LlamaCpp => {
                // 首次尝试带 --reasoning-budget 0（对 Qwen3/3.5 关闭思考）；若用户使用旧版自定义 llama-server 不支持该参数则自动回退重试。
                let first = self
                    .spawn_and_wait_llama_server(
                        &runtime_status.server_path,
                        &spec,
                        &settings,
                        spec.disable_thinking,
                    )
                    .await;
                match first {
                    Ok(port) => Ok((port, String::new())),
                    Err(err) => {
                        if self.shutting_down.load(Ordering::SeqCst) {
                            Err(err)
                        } else {
                            let diag_lower = self
                                .inner
                                .lock()
                                .map(|g| g.last_stderr_diag.to_ascii_lowercase())
                                .unwrap_or_default();
                            if spec.disable_thinking
                                && (diag_lower.contains("reasoning-budget")
                                    || diag_lower.contains("unknown argument")
                                    || diag_lower.contains("invalid argument"))
                            {
                                if let Ok(mut inner) = self.inner.lock() {
                                    inner.last_stderr_diag.clear();
                                }
                                self.push_log(
                                    "warning",
                                    "当前 llama-server 版本不支持 --reasoning-budget 参数，自动回退兼容模式重试。",
                                );
                                self.spawn_and_wait_llama_server(
                                    &runtime_status.server_path,
                                    &spec,
                                    &settings,
                                    false,
                                )
                                .await
                                .map(|p| (p, String::new()))
                            } else {
                                Err(err)
                            }
                        }
                    }
                }
            }
            LocalEngineKind::Basalt => self.spawn_and_wait_basalt_server(&spec, &settings).await,
            LocalEngineKind::Strata => self.spawn_and_wait_strata_server(&spec, &settings).await,
        };

        // 启动等待结束后再次核对是否已被关闭或正在退出，防止留下孤儿进程。
        let still_enabled = !self.shutting_down.load(Ordering::SeqCst)
            && self
                .inner
                .lock()
                .map(|g| g.settings.enabled)
                .unwrap_or(false);
        if !still_enabled {
            self.stop_child_locked("本地模型托管已关闭，已清理启动中的子进程。");
            return Err(CoreError::user("本地模型托管已关闭。"));
        }

        let preserve_upstream_sampling = spec.format == LocalModelFormat::BasaltConfig;
        match result {
            Ok((internal_port, upstream_model_id)) => {
                if let Ok(mut c_guard) = self.child.lock()
                    && let Some(ref mut running) = *c_guard
                {
                    running.upstream_model_id = upstream_model_id.clone();
                    running.preserve_upstream_sampling = preserve_upstream_sampling;
                }
                let snap = {
                    let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    inner.phase = "running".to_string();
                    inner.loaded_model_id = spec.id.clone();
                    inner.loaded_model_name = spec.name.clone();
                    inner.loaded_model_path = spec.path.to_string_lossy().to_string();
                    inner.last_activity_at = Instant::now();
                    inner.game_exited_at = None;
                    inner.last_error.clear();
                    push_log_locked(
                        &mut inner,
                        "success",
                        format!(
                            "本地模型「{}」的推理服务已就绪（{}）。",
                            spec.name,
                            settings.engine.short_name()
                        ),
                    );
                    build_snapshot(&inner)
                };
                self.emit_status(snap);
                Ok(ReadyEngine {
                    client: spec.client.clone(),
                    engine: settings.engine,
                    internal_port,
                    disable_thinking: spec.disable_thinking,
                    upstream_model_id,
                    preserve_upstream_sampling,
                })
            }
            Err(err) => {
                self.stop_child_locked("模型启动失败，已清理子进程。");
                self.record_error(&err.explain());
                Err(err)
            }
        }
    }

    async fn spawn_and_wait_llama_server(
        self: &Arc<Self>,
        server_exe: &str,
        spec: &ActiveModelSpec,
        settings: &LocalModelSettings,
        pass_reasoning_budget: bool,
    ) -> CoreResult<u16> {
        let internal_port = allocate_free_loopback_port()?;
        // 托管纯 CPU 引擎固定 -ngl 0；外部静态编译版若用户显式设置了 gpu_layers > 0 则尊重用户设置。
        let ngl = match settings.backend {
            RuntimeBackend::Cpu if settings.custom_server_path.trim().is_empty() => 0,
            RuntimeBackend::Cpu if settings.gpu_layers <= 0 => 0,
            _ if settings.gpu_layers < 0 => 99,
            _ => settings.gpu_layers,
        };

        let mut cmd = Command::new(server_exe);
        // 便携版 / 自编译版的 DLL 与 exe 同目录，显式把工作目录设到该处，避免 DLL 搜索路径差异导致加载失败。
        if let Some(dir) = Path::new(server_exe).parent() {
            cmd.current_dir(dir);
        }
        cmd.arg("-m")
            .arg(&spec.path)
            .arg("--host")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(internal_port.to_string())
            .arg("-c")
            .arg(settings.ctx_size.to_string())
            .arg("-ngl")
            .arg(ngl.to_string())
            .arg("--no-webui");
        if pass_reasoning_budget {
            cmd.arg("--reasoning-budget").arg("0");
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        validate_windows_executable(Path::new(server_exe))
            .map_err(|reason| CoreError::user(format!("启动 llama-server.exe 失败：{reason}")))?;

        let child = spawn_without_error_dialogs(&mut cmd)
            .map_err(|e| CoreError::user(format!("启动 llama-server.exe 失败：{e}")))?;

        self.attach_and_wait_child(
            LocalEngineKind::LlamaCpp,
            child,
            internal_port,
            spec,
            SERVER_STARTUP_TIMEOUT_SECS,
        )
        .await?;
        Ok(internal_port)
    }

    async fn spawn_and_wait_basalt_server(
        self: &Arc<Self>,
        spec: &ActiveModelSpec,
        settings: &LocalModelSettings,
    ) -> CoreResult<(u16, String)> {
        let layout = locate_basalt_installation(Path::new(settings.basalt_server_path.trim()))?;
        let info = describe_external_basalt(
            &layout.exe_path,
            &settings.basalt_python_path,
            false,
        )?;
        let internal_port = allocate_free_loopback_port()?;

        let mut cmd = Command::new(&layout.exe_path);
        cmd.current_dir(&layout.root_dir);
        if let Some(bin_dir) = layout.exe_path.parent() {
            prepend_path_env(&mut cmd, bin_dir);
        }
        cmd.env("PYTHONUTF8", "1").env("PYTHONUNBUFFERED", "1");

        cmd.arg("serve");
        match spec.format {
            LocalModelFormat::BasaltConfig => {
                cmd.arg("--config").arg(&spec.path);
            }
            _ => {
                cmd.arg(&spec.path)
                    .arg("--max-context")
                    .arg(settings.ctx_size.to_string())
                    .arg("--fit-max-tokens");
                if let Some(kv) = settings.basalt_kv_cache.cli_value() {
                    cmd.arg("--kv").arg(kv);
                }
            }
        }
        // 若用户显式指定了 Python，或目录内无 .venv 而回退到系统 Python，显式传递 --python 确保环境一致。
        let should_pass_python = !info.python_path.is_empty()
            && (!settings.basalt_python_path.trim().is_empty() || layout.venv_python.is_none());
        if should_pass_python {
            cmd.arg("--python").arg(&info.python_path);
        }
        cmd.arg("--host")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(internal_port.to_string())
            .arg("--totals-file")
            .arg("off");

        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        validate_windows_executable(&layout.exe_path)
            .map_err(|reason| CoreError::user(format!("启动 basalt.exe 失败：{reason}")))?;

        let child = spawn_without_error_dialogs(&mut cmd)
            .map_err(|e| CoreError::user(format!("启动 basalt.exe 失败：{e}")))?;

        let upstream_model = self
            .attach_and_wait_child(
                LocalEngineKind::Basalt,
                child,
                internal_port,
                spec,
                MOE_STARTUP_TIMEOUT_SECS,
            )
            .await?;
        Ok((internal_port, upstream_model))
    }

    async fn spawn_and_wait_strata_server(
        self: &Arc<Self>,
        spec: &ActiveModelSpec,
        settings: &LocalModelSettings,
    ) -> CoreResult<(u16, String)> {
        let first = self
            .spawn_and_wait_strata_once(spec, settings, false)
            .await;
        match first {
            Ok(res) => Ok(res),
            Err(err) => {
                if self.shutting_down.load(Ordering::SeqCst) {
                    return Err(err);
                }
                let diag_lower = self
                    .inner
                    .lock()
                    .map(|g| g.last_stderr_diag.to_ascii_lowercase())
                    .unwrap_or_default();
                // 兼容不同版本 Strata server.py 的 --config / --profile 参数差异，自动回退一次。
                if diag_lower.contains("unrecognized arguments")
                    && diag_lower.contains("--config")
                {
                    if let Ok(mut inner) = self.inner.lock() {
                        inner.last_stderr_diag.clear();
                    }
                    self.push_log(
                        "warning",
                        "当前 Strata 版本不接受 --config 参数，自动切换为 --profile 参数重试。",
                    );
                    self.spawn_and_wait_strata_once(spec, settings, true).await
                } else {
                    Err(err)
                }
            }
        }
    }

    async fn spawn_and_wait_strata_once(
        self: &Arc<Self>,
        spec: &ActiveModelSpec,
        settings: &LocalModelSettings,
        force_profile_flag: bool,
    ) -> CoreResult<(u16, String)> {
        let layout = locate_strata_installation(Path::new(settings.strata_server_path.trim()))?;
        let info = describe_external_strata(
            &layout.root_dir,
            &settings.strata_python_path,
            false,
        )?;
        if info.python_path.trim().is_empty() {
            return Err(CoreError::user(
                "未找到 Strata 所需的 Python 解释器，请先运行 Strata 的初始化或指定 python.exe。",
            ));
        }
        let internal_port = allocate_free_loopback_port()?;

        let mut cmd = Command::new(&info.python_path);
        cmd.current_dir(&layout.root_dir);
        if let Some(exe_dir) = layout.engine_exe.as_deref().and_then(Path::parent) {
            prepend_path_env(&mut cmd, exe_dir);
        }
        cmd.env("PYTHONUTF8", "1").env("PYTHONUNBUFFERED", "1");

        cmd.arg(&layout.server_script);
        set_strata_profile_args(&mut cmd, layout.uses_strata_cli, force_profile_flag, &spec.path);
        cmd.arg("--host")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(internal_port.to_string());

        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        validate_windows_executable(Path::new(&info.python_path))
            .map_err(|reason| CoreError::user(format!("启动 Strata 服务进程失败：{reason}")))?;

        let child = spawn_without_error_dialogs(&mut cmd)
            .map_err(|e| CoreError::user(format!("启动 Strata 服务进程失败：{e}")))?;

        let upstream_model = self
            .attach_and_wait_child(
                LocalEngineKind::Strata,
                child,
                internal_port,
                spec,
                MOE_STARTUP_TIMEOUT_SECS,
            )
            .await?;
        Ok((internal_port, upstream_model))
    }

    async fn attach_and_wait_child(
        self: &Arc<Self>,
        engine: LocalEngineKind,
        mut child: Child,
        internal_port: u16,
        spec: &ActiveModelSpec,
        timeout_secs: u64,
    ) -> CoreResult<String> {
        let fallback_model_name = spec.api_model_name.as_str();
        let lazy_config = spec.lazy_config;
        let job = ChildJobObject::new();
        if let Some(ref j) = job
            && !j.assign_pid(child.id())
        {
            self.push_log(
                "warning",
                format!(
                    "未能将 {} 绑定到系统作业对象，请勿强杀管理器以免残留进程。",
                    engine.short_name()
                ),
            );
        }

        let stdout_reader = child.stdout.take().map(|stdout| {
            let mgr = Arc::clone(self);
            std::thread::spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        mgr.ingest_engine_line(engine, trimmed, false);
                    }
                }
            })
        });
        let stderr_reader = child.stderr.take().map(|stderr| {
            let mgr = Arc::clone(self);
            std::thread::spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        mgr.ingest_engine_line(engine, trimmed, true);
                    }
                }
            })
        });

        if self.shutting_down.load(Ordering::SeqCst) {
            if let Some(ref j) = job {
                j.terminate();
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err(CoreError::user("管理器正在退出，已取消本地模型加载。"));
        }

        {
            let mut c_guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
            *c_guard = Some(RunningChild {
                client: spec.client.clone(),
                child,
                engine,
                internal_port,
                disable_thinking: spec.disable_thinking,
                upstream_model_id: fallback_model_name.to_string(),
                preserve_upstream_sampling: false,
                _job: job,
                stdout_reader,
                stderr_reader,
            });
        }

        let health_url = format!("http://127.0.0.1:{internal_port}/health");
        let models_url = format!("http://127.0.0.1:{internal_port}/v1/models");
        let status_url = format!("http://127.0.0.1:{internal_port}/v1/status");
        let client = &spec.client;
        let deadline = Instant::now() + Duration::from_secs(timeout_secs);
        let mut last_logged_pct: Option<i64> = None;
        let mut idle_polls: u32 = 0;

        while Instant::now() < deadline {
            if self.shutting_down.load(Ordering::SeqCst) {
                return Err(CoreError::user("管理器正在退出，已停止本地模型。"));
            }

            // 严格遵守全局锁序：先在 child 锁内取出已退出子进程并释放 child 锁，再等待 stdout/stderr 读取线程排空后锁 inner。
            let exited_info = {
                let mut c_guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
                let status = match c_guard.as_mut() {
                    Some(running) => running.child.try_wait().ok().flatten(),
                    None => return Err(CoreError::user("本地引擎已停止。")),
                };
                status.map(|st| {
                    let mut taken = c_guard.take();
                    let out_reader = taken.as_mut().and_then(|r| r.stdout_reader.take());
                    let err_reader = taken.and_then(|r| r.stderr_reader);
                    (st, out_reader, err_reader)
                })
            };

            if let Some((status, out_reader, err_reader)) = exited_info {
                let _ = tokio::task::spawn_blocking(move || {
                    if let Some(handle) = out_reader {
                        let _ = handle.join();
                    }
                    if let Some(handle) = err_reader {
                        let _ = handle.join();
                    }
                })
                .await;
                let diag = self
                    .inner
                    .lock()
                    .map(|g| g.last_stderr_diag.clone())
                    .unwrap_or_default();
                let detail = if diag.is_empty() {
                    format!(
                        "本地模型启动失败（{} 退出码 {:?}），请查看下方日志。",
                        engine.short_name(),
                        status.code()
                    )
                } else {
                    diag
                };
                return Err(CoreError::user(detail));
            }

            if let Ok(resp) = client.get(&health_url).timeout(Duration::from_secs(2)).send().await {
                let status = resp.status();
                let body_bytes = resp.bytes().await.unwrap_or_default();
                let parsed = serde_json::from_slice::<Value>(&body_bytes).ok();

                match engine {
                    LocalEngineKind::LlamaCpp => {
                        if status.is_success() {
                            return Ok(String::new());
                        }
                    }
                    LocalEngineKind::Basalt => {
                        if status == reqwest::StatusCode::SERVICE_UNAVAILABLE {
                            if let Some(err_msg) = extract_basalt_startup_failure(parsed.as_ref()) {
                                return Err(CoreError::user(format!(
                                    "Basalt 启动检查失败：{err_msg}"
                                )));
                            }
                        } else if status.is_success() {
                            let loaded = parsed.as_ref().and_then(|v| v.get("loaded")).and_then(Value::as_bool);
                            let loading = parsed
                                .as_ref()
                                .and_then(|v| v.get("loading"))
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            let health_status = parsed
                                .as_ref()
                                .and_then(|v| v.get("status"))
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            if let Some(pct) = parsed
                                .as_ref()
                                .and_then(|v| v.get("percent"))
                                .and_then(Value::as_f64)
                            {
                                let pct_int = pct.round() as i64;
                                let should_log = last_logged_pct
                                    .is_none_or(|prev| pct_int >= prev + 10 || (pct_int == 100 && prev < 100));
                                if loading && pct_int > 0 && should_log {
                                    last_logged_pct = Some(pct_int);
                                    self.push_log(
                                        "info",
                                        format!("Basalt 正在加载权重（{pct_int}%）…"),
                                    );
                                }
                            }

                            let ready = !loading
                                && (loaded == Some(true) || (loaded.is_none() && health_status == "ok"));
                            if loaded == Some(false) && !loading && health_status == "ok" {
                                // 注册完成和加载成功是两件事。按槽位状态选出能接收首条请求的模型。
                                idle_polls += 1;
                                let poll_interval = if lazy_config { 4 } else { 12 };
                                if idle_polls >= poll_interval {
                                    idle_polls = 0;
                                    if let Ok(resp) = client.get(&status_url).timeout(Duration::from_secs(2)).send().await {
                                        if resp.status().is_success() {
                                            if let Ok(frame) = resp.json::<Value>().await
                                                && let Some(model) = basalt_available_model(&frame, fallback_model_name)?
                                            {
                                                if model != fallback_model_name {
                                                    self.push_log("info", format!("Basalt 已选择可用模型「{model}」。"));
                                                }
                                                return Ok(model.to_owned());
                                            }
                                        } else if lazy_config && resp.status() == reqwest::StatusCode::NOT_FOUND {
                                            // 旧服务没有 /v1/status，延迟加载时仍可由首条请求唤醒。
                                            return Ok(resolve_upstream_model_id(
                                                client, &models_url, parsed.as_ref(), fallback_model_name,
                                            ).await);
                                        }
                                    }
                                }
                            } else {
                                idle_polls = 0;
                            }
                            if ready {
                                let model_id = resolve_upstream_model_id(
                                    client,
                                    &models_url,
                                    parsed.as_ref(),
                                    fallback_model_name,
                                )
                                .await;
                                return Ok(model_id);
                            }
                        }
                    }
                    LocalEngineKind::Strata => {
                        if status.is_success()
                            && let Some(health) = parsed.as_ref()
                            && strata_ready(health, lazy_config)?
                        {
                            return Ok(resolve_upstream_model_id(
                                client, &models_url, Some(health), fallback_model_name,
                            ).await);
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }

        Err(CoreError::user(format!(
            "本地模型加载超时（{} 秒内未就绪），可能是模型过大或磁盘读取较慢。",
            timeout_secs
        )))
    }

    fn ingest_engine_line(&self, engine: LocalEngineKind, line: &str, is_stderr: bool) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let lower = line.to_ascii_lowercase();

        // 把常见底层英文报错转译为中文诊断提示
        let translated = if lower.contains("out of memory")
            || lower.contains("failed to allocate")
            || lower.contains("vk_error_out_of_device_memory")
            || lower.contains("cuda error: out of memory")
        {
            Some("显存或内存不足（OOM）：请换用更小一档的模型、减小上下文长度，或在设置中调低 GPU 卸载层数。")
        } else if lower.contains("vk_error_initialization_failed") || lower.contains("no vulkan") {
            Some("Vulkan 显卡加速初始化失败：请更新显卡驱动，或在引擎后端切换为「纯 CPU」模式。")
        } else if lower.contains("cudart") || lower.contains("cublas") {
            if engine == LocalEngineKind::Basalt {
                Some("缺少 CUDA 13 运行库（cudart64_13.dll / cublas64_13.dll）：请确认 CUDA 13 DLL 在 Basalt 的 bin 目录或系统 PATH 中。")
            } else {
                Some("CUDA 运行库缺失或显卡驱动不兼容：建议切回默认的 Vulkan 后端。")
            }
        } else if (lower.contains("sm_120") || lower.contains("blackwell"))
            && (lower.contains("require")
                || lower.contains("unsupported")
                || lower.contains("incompatible")
                || lower.contains("compute capability")
                || lower.contains("no kernel image"))
        {
            Some("Basalt 需要 NVIDIA Blackwell 架构显卡（如 RTX 50 系列 / compute capability 12.0+）。")
        } else if lower.contains("no module named") {
            Some("Python 环境缺少必要依赖包：请确认已在对应引擎的 .venv 中执行 pip install -r requirements.txt。")
        } else if lower.contains("python 3.12 or newer is required") {
            Some("Basalt 服务层需要 Python 3.12 及以上版本，请在设置中指定正确的 .venv 或 Python 3.12+ 路径。")
        } else if lower.contains("basalt requires v2 config") {
            Some("Basalt 仅支持 v2 版本配置文件，请先使用 tools/migrations/config_v1_to_v2.py 升级。")
        } else if lower.contains("invalid magic") || lower.contains("failed to load model") {
            Some("无法加载模型文件：模型文件可能不完整、损坏或与当前引擎版本不兼容。")
        } else if lower.contains("reasoning-budget")
            || lower.contains("unknown argument")
            || lower.contains("unrecognized arguments")
        {
            inner.last_stderr_diag = line.to_string();
            None
        } else if lower.starts_with("[server] error:") || lower.contains("basalt crash:") {
            // Basalt 服务层的 [server] error: 与 basalt crash: 均打印在 stdout 而非 stderr，不按 is_stderr 门控。
            inner.last_stderr_diag = line.to_string();
            None
        } else {
            None
        };

        if let Some(cn) = translated {
            inner.last_stderr_diag = cn.to_string();
            push_log_locked(&mut inner, "error", cn.to_string());
        }

        // 只收录有诊断价值的输出，过滤刷屏进度点
        let noisy = line.starts_with("....") || lower.contains("slot print_timing");
        if !noisy {
            let is_engine_stdout_error =
                lower.starts_with("[server] error:") || lower.contains("basalt crash:");
            let level = if is_engine_stdout_error
                || (is_stderr && (lower.contains("error") || lower.contains("failed")))
            {
                "error"
            } else {
                "info"
            };
            let clipped = if line.chars().count() > 260 {
                let s: String = line.chars().take(260).collect();
                format!("{s}…")
            } else {
                line.to_string()
            };
            push_log_locked(
                &mut inner,
                level,
                format!("[{}] {clipped}", engine.log_tag()),
            );
        }
    }

    fn stop_child_locked(&self, reason: &str) {
        let stopped_any = {
            let mut c_guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(mut running) = c_guard.take() {
                // 先通过 Windows Job Object 终止整棵进程树（涵盖 Basalt/Strata 的 Python 层及推理子进程），再回收句柄。
                if let Some(ref job) = running._job {
                    job.terminate();
                }
                let _ = running.child.kill();
                let _ = running.child.wait();
                true
            } else {
                false
            }
        };

        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.loaded_model_id.clear();
        inner.loaded_model_name.clear();
        inner.loaded_model_path.clear();
        inner.game_exited_at = None;
        if inner.settings.enabled && inner.gateway_listening {
            inner.phase = "standby".to_string();
        } else {
            inner.phase = "disabled".to_string();
        }
        if stopped_any && !reason.is_empty() {
            push_log_locked(&mut inner, "info", reason.to_string());
        }
    }

    fn record_error(&self, message: &str) {
        let snap = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.phase = "error".to_string();
            inner.last_error = message.to_string();
            push_log_locked(&mut inner, "error", message.to_string());
            build_snapshot(&inner)
        };
        self.emit_status(snap);
    }

    fn note_game_pid(&self, pid: Option<u32>) {
        if let Some(p) = pid
            && p > 4
            && is_pid_alive_with_time(p, None)
        {
            let ct = process_creation_time(p);
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.tracked_game_pids.insert(p, ct);
            inner.game_exited_at = None;
        }
    }

    pub fn note_game_exit(&self, pid: Option<u32>) {
        let snap = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(p) = pid {
                inner.tracked_game_pids.remove(&p);
            } else {
                inner.tracked_game_pids.clear();
            }
            if inner.tracked_game_pids.is_empty() {
                inner.game_exited_at = Some(Instant::now());
                if inner.settings.unload_after_game_exit_enabled && self.has_running_child() {
                    let exit_secs = inner.settings.unload_after_game_exit_secs;
                    push_log_locked(
                        &mut inner,
                        "info",
                        format!("收到游戏退出信号，将在 {exit_secs} 秒后自动释放显存与内存。"),
                    );
                }
            }
            build_snapshot(&inner)
        };
        self.emit_status(snap);
    }
}

impl Drop for LocalModelManager {
    fn drop(&mut self) {
        self.shutdown_sync();
    }
}

fn push_log_locked(inner: &mut GatewayInner, level: &str, message: String) {
    let id = inner.next_log_id;
    inner.next_log_id += 1;
    let time = Local::now().format("%H:%M:%S").to_string();
    if inner.logs.len() >= MAX_LOG_ENTRIES {
        inner.logs.pop_front();
    }
    inner.logs.push_back(LocalLogEntry {
        id,
        time,
        level: level.to_string(),
        message,
    });
}

fn build_snapshot(inner: &GatewayInner) -> LocalRuntimeSnapshot {
    let mut pids: Vec<u32> = inner.tracked_game_pids.keys().copied().collect();
    pids.sort_unstable();

    let is_running = inner.phase == "running";
    let exit_countdown = if is_running
        && inner.settings.unload_after_game_exit_enabled
        && inner.tracked_game_pids.is_empty()
    {
        inner.game_exited_at.map(|t| {
            inner
                .settings
                .unload_after_game_exit_secs
                .saturating_sub(t.elapsed().as_secs())
        })
    } else {
        None
    };

    let idle_countdown = if is_running && inner.settings.idle_unload_enabled {
        let total = inner.settings.idle_unload_minutes * 60;
        Some(total.saturating_sub(inner.last_activity_at.elapsed().as_secs()))
    } else {
        None
    };

    LocalRuntimeSnapshot {
        phase: inner.phase.clone(),
        active_engine: inner.settings.engine,
        gateway_listening: inner.gateway_listening,
        gateway_port: inner.gateway_port,
        loaded_model_id: inner.loaded_model_id.clone(),
        loaded_model_name: inner.loaded_model_name.clone(),
        loaded_model_path: inner.loaded_model_path.clone(),
        active_game_pids: pids,
        exit_unload_countdown_secs: exit_countdown,
        idle_unload_countdown_secs: idle_countdown,
        last_error: inner.last_error.clone(),
        total_requests: inner.total_requests,
        last_latency_ms: inner.last_latency_ms,
        last_tokens_per_sec: inner.last_tokens_per_sec,
    }
}

fn allocate_free_loopback_port() -> CoreResult<u16> {
    let sock = StdTcpListener::bind("127.0.0.1:0")?;
    Ok(sock.local_addr()?.port())
}

struct InFlightGuard {
    mgr: Arc<LocalModelManager>,
}

impl InFlightGuard {
    fn acquire(mgr: Arc<LocalModelManager>) -> Self {
        if let Ok(mut inner) = mgr.inner.lock() {
            inner.in_flight_requests += 1;
            inner.last_activity_at = Instant::now();
        }
        Self { mgr }
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.mgr.inner.lock() {
            inner.in_flight_requests = inner.in_flight_requests.saturating_sub(1);
            inner.last_activity_at = Instant::now();
        }
    }
}

fn prepend_path_env(cmd: &mut Command, dir: &Path) {
    let existing = std::env::var_os("PATH");
    let mut paths = vec![dir.to_path_buf()];
    if let Some(ref val) = existing {
        paths.extend(std::env::split_paths(val));
    }
    if let Ok(joined) = std::env::join_paths(paths) {
        cmd.env("PATH", joined);
    }
}

fn extract_basalt_startup_failure(parsed: Option<&Value>) -> Option<String> {
    let startup = parsed?.get("startup")?;
    let state = startup.get("state").and_then(Value::as_str).unwrap_or("");
    let total = startup.get("total").and_then(Value::as_u64).unwrap_or(0);
    let failed = startup.get("failed").and_then(Value::as_array)?;
    if failed.is_empty() {
        return None;
    }
    if state == "ready" || (total > 0 && failed.len() as u64 >= total) {
        let msgs: Vec<String> = failed
            .iter()
            .filter_map(|item| {
                let m = item.get("model").and_then(Value::as_str).unwrap_or("model");
                let e = item.get("error").and_then(Value::as_str)?;
                Some(format!("{m}: {e}"))
            })
            .collect();
        if !msgs.is_empty() {
            return Some(msgs.join("；"));
        }
    }
    None
}

fn set_strata_profile_args(cmd: &mut Command, cli: bool, force_profile_flag: bool, profile: &Path) {
    if cli {
        cmd.arg("serve");
    }
    let flag = if cli || force_profile_flag { "--profile" } else { "--config" };
    // 直接运行 server.py 时上游默认选择 mock，两个入口都显式选择推理引擎。
    cmd.args(["--engine", "strata", flag]).arg(profile);
}

fn strata_ready(health: &Value, lazy: bool) -> CoreResult<bool> {
    let status = health["status"].as_str().unwrap_or("").to_ascii_lowercase();
    if matches!(status.as_str(), "failed" | "error")
        || health.get("error").is_some_and(|e| !e.is_null() && e != "")
    {
        return Err(CoreError::user("Strata 健康检查报告加载失败，请查看引擎日志。"));
    }
    if health["loading"].as_bool() == Some(true) {
        return Ok(false);
    }
    let loaded = health["loaded"].as_bool();
    Ok(match status.as_str() {
        "ok" | "ready" | "healthy" => loaded != Some(false) || lazy,
        "" => loaded == Some(true),
        _ => false,
    })
}

fn strata_authorization(profile: &Value, env_key: Option<&str>) -> CoreResult<Option<HeaderValue>> {
    // Strata 优先读取环境变量。字符串按逗号分隔，JSON 数组中的单个密钥则可以包含逗号。
    let raw = env_key.filter(|s| !s.is_empty()).or_else(|| profile["api_key"].as_str());
    if raw.is_some_and(|s| s.trim().eq_ignore_ascii_case("none")) {
        return Ok(None);
    }
    let primary = match raw {
        Some(s) => s.split(',').map(str::trim).find(|k| !k.is_empty()),
        None => profile["api_key"].as_array().and_then(|a| a.first()).and_then(Value::as_str),
    };
    let key = primary.or_else(|| profile["api_keys"].as_object()?.keys().next().map(String::as_str));
    let Some(key) = key else { return Ok(None) };
    let mut header = HeaderValue::from_bytes(format!("Bearer {}", key.trim()).as_bytes())
        .map_err(|_| CoreError::user("Strata API 密钥包含无效的 HTTP 头字符。"))?;
    header.set_sensitive(true);
    Ok(Some(header))
}

fn upstream_client(authorization: Option<HeaderValue>) -> CoreResult<reqwest::Client> {
    let mut headers = HeaderMap::new();
    if let Some(value) = authorization {
        headers.insert(AUTHORIZATION, value);
    }
    // 客户端仅供此子进程的内部回环地址使用，密钥不经代理或重定向。
    Ok(reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .default_headers(headers)
        .build()?)
}

fn basalt_available_model<'a>(frame: &'a Value, preferred: &str) -> CoreResult<Option<&'a str>> {
    if frame.pointer("/startup/state").and_then(Value::as_str).is_some_and(|s| s != "ready") {
        return Ok(None);
    }
    let rows = frame["models"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut failures = Vec::new();
    let mut available = Vec::new();
    let mut loading = false;
    for row in rows {
        let Some(id) = row["id"].as_str().filter(|id| !id.is_empty()) else { continue };
        match row.pointer("/status/value").and_then(Value::as_str) {
            Some("loaded") => return Ok(Some(id)),
            Some("unloaded") => available.push(id),
            Some("starting" | "loading") => loading = true,
            Some("failed") => {
                let detail = row.pointer("/status/error").and_then(Value::as_str).unwrap_or("加载失败");
                failures.push(format!("{id}：{detail}"));
            }
            _ => {}
        }
    }
    if let Some(model) = available.iter().find(|&&id| id == preferred).or(available.first()) {
        return Ok(Some(*model));
    }
    if loading {
        return Ok(None);
    }
    let detail = if failures.is_empty() {
        extract_basalt_startup_failure(Some(frame)).unwrap_or_else(|| "配置中没有可用模型。".into())
    } else {
        failures.join("；")
    };
    Err(CoreError::user(format!("Basalt 启动检查失败：{detail}")))
}

async fn resolve_upstream_model_id(
    client: &reqwest::Client,
    models_url: &str,
    health_json: Option<&Value>,
    fallback: &str,
) -> String {
    if let Some(m) = health_json
        .and_then(|v| v.get("model"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return m.to_string();
    }
    if let Ok(resp) = client.get(models_url).timeout(Duration::from_secs(2)).send().await
        && resp.status().is_success()
        && let Ok(bytes) = resp.bytes().await
        && let Ok(val) = serde_json::from_slice::<Value>(&bytes)
        && let Some(first_id) = val
            .get("data")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|item| item.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return first_id.to_string();
    }
    fallback.trim().to_string()
}

/// 对发往本机推理引擎的聊天请求做稳健性增强（默认 llama.cpp 语义，保留旧函数签名兼容）。
pub fn prepare_local_chat_payload(raw_body: &[u8], disable_thinking: bool) -> CoreResult<Vec<u8>> {
    prepare_local_chat_payload_for_engine(
        raw_body,
        LocalEngineKind::LlamaCpp,
        "",
        disable_thinking,
    )
}

/// 按目标引擎协议调整发往上游的 `/v1/chat/completions` 请求体：
/// - 将 `json_object` 升级为针对 `{"translations":[...]}` 的严格 `json_schema`（触发 GBNF / grammar 约束）
/// - 为 Basalt / Strata 将 `"model": "local-managed"` 改写为上游实际注册模型名，避免多模型配置返回 404
/// - llama.cpp 使用 `repeat_penalty`，Basalt / Strata 使用 `repetition_penalty`
/// - 剥离云端 `thinking` 对象，并按引擎约定显式关闭思考模式
pub fn prepare_local_chat_payload_for_engine(
    raw_body: &[u8],
    engine: LocalEngineKind,
    upstream_model_id: &str,
    disable_thinking: bool,
) -> CoreResult<Vec<u8>> {
    prepare_local_chat_payload_for_engine_opts(
        raw_body,
        engine,
        upstream_model_id,
        disable_thinking,
        false,
    )
}

/// 扩展版请求体适配：当 `preserve_upstream_sampling` 为 true（如用户自定义 `basalt_config.json`）时，
/// 不自动注入默认 `repetition_penalty`，保留用户配置文件中的采样调优参数。
pub fn prepare_local_chat_payload_for_engine_opts(
    raw_body: &[u8],
    engine: LocalEngineKind,
    upstream_model_id: &str,
    disable_thinking: bool,
    preserve_upstream_sampling: bool,
) -> CoreResult<Vec<u8>> {
    let mut val: Value = serde_json::from_slice(raw_body)
        .map_err(|_| CoreError::user("本地网关收到无效的 JSON 请求体。"))?;
    let Some(obj) = val.as_object_mut() else {
        return Err(CoreError::user("本地网关请求体必须是 JSON 对象。"));
    };

    obj.remove("thinking");
    if engine != LocalEngineKind::LlamaCpp && !upstream_model_id.trim().is_empty() {
        obj.insert(
            "model".into(),
            Value::String(upstream_model_id.trim().to_string()),
        );
    }

    if disable_thinking {
        obj.insert(
            "chat_template_kwargs".into(),
            json!({ "enable_thinking": false }),
        );
        if engine == LocalEngineKind::Basalt {
            obj.insert("enable_thinking".into(), json!(false));
        }
    }

    match engine {
        LocalEngineKind::LlamaCpp => {
            if !obj.contains_key("repeat_penalty") && !obj.contains_key("repetition_penalty") {
                obj.insert("repeat_penalty".into(), json!(1.08));
            }
        }
        LocalEngineKind::Basalt | LocalEngineKind::Strata => {
            if let Some(rp) = obj.remove("repeat_penalty") {
                obj.entry("repetition_penalty").or_insert(rp);
            } else if !preserve_upstream_sampling && !obj.contains_key("repetition_penalty") {
                obj.insert("repetition_penalty".into(), json!(1.08));
            }
        }
    }

    let wants_json = obj
        .get("response_format")
        .and_then(|rf| rf.get("type"))
        .and_then(Value::as_str)
        == Some("json_object");
    let mentions_translations = obj
        .get("messages")
        .and_then(Value::as_array)
        .is_some_and(|msgs| {
            msgs.iter().any(|m| {
                m.get("content")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.contains("translations"))
            })
        });

    if wants_json && mentions_translations {
        obj.insert(
            "response_format".into(),
            json!({
                "type": "json_schema",
                "json_schema": {
                    "name": "renpy_translations",
                    "strict": true,
                    "schema": {
                        "type": "object",
                        "properties": {
                            "translations": {
                                "type": "array",
                                "items": { "type": "string" }
                            }
                        },
                        "required": ["translations"],
                        "additionalProperties": false
                    }
                }
            }),
        );
    }

    serde_json::to_vec(&val).map_err(|e| CoreError::Other(e.to_string()))
}

/// 当上游（如关闭了 `--grammar` 的 Basalt 配置）拒绝 `json_schema` / `json_object` 返回 400 时，逐步降级重试。
pub fn downgrade_response_format_payload(payload: &[u8]) -> Option<Vec<u8>> {
    let mut val: Value = serde_json::from_slice(payload).ok()?;
    let obj = val.as_object_mut()?;
    let rf_type = obj
        .get("response_format")
        .and_then(|rf| rf.get("type"))
        .and_then(Value::as_str)?;
    if rf_type == "json_schema" {
        obj.insert("response_format".into(), json!({ "type": "json_object" }));
        return serde_json::to_vec(&val).ok();
    }
    if rf_type == "json_object" {
        obj.remove("response_format");
        return serde_json::to_vec(&val).ok();
    }
    None
}

struct ParsedHttpRequest {
    method: String,
    path: String,
    headers: Map<String, Value>,
    body: Vec<u8>,
}

fn is_valid_loopback_host(host_header: &str) -> bool {
    let trimmed = host_header.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((ip, after)) = rest.split_once(']') else {
            return false;
        };
        if ip != "::1" {
            return false;
        }
        return after.is_empty()
            || after
                .strip_prefix(':')
                .is_some_and(|p| p.parse::<u16>().is_ok());
    }
    let (host, port_opt) = match trimmed.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (trimmed, None),
    };
    let port_ok = port_opt.is_none_or(|p| p.parse::<u16>().is_ok());
    port_ok && (host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1")
}

async fn handle_http_connection(mgr: Arc<LocalModelManager>, mut stream: TcpStream) {
    let req = match read_http_request(&mut stream).await {
        Ok(r) => r,
        Err(_) => return,
    };

    // 防范跨站请求伪造（CSRF）与 DNS Rebinding：拒绝任何携带 Origin 的浏览器请求与非回环 Host。
    if req.headers.contains_key("origin") {
        let body = br#"{"error":{"message":"Cross-origin requests are not allowed"}}"#;
        let _ = write_http_response(&mut stream, 403, "Forbidden", "application/json", body).await;
        return;
    }
    if let Some(host) = req.headers.get("host").and_then(Value::as_str)
        && !is_valid_loopback_host(host)
    {
        let body = br#"{"error":{"message":"Invalid Host header"}}"#;
        let _ = write_http_response(&mut stream, 403, "Forbidden", "application/json", body).await;
        return;
    }
    if req.method == "POST" {
        let ct_ok = req
            .headers
            .get("content-type")
            .and_then(Value::as_str)
            .is_some_and(|ct| ct.trim().to_ascii_lowercase().starts_with("application/json"));
        if !ct_ok {
            let body = br#"{"error":{"message":"Content-Type must be application/json"}}"#;
            let _ = write_http_response(
                &mut stream,
                415,
                "Unsupported Media Type",
                "application/json",
                body,
            )
            .await;
            return;
        }
    }

    let clean_path = req
        .path
        .split('?')
        .next()
        .unwrap_or(&req.path)
        .trim_end_matches('/');

    let renpy_pid = req
        .headers
        .get("x-renpy-pid")
        .and_then(Value::as_str)
        .and_then(|s| s.trim().parse::<u32>().ok());

    match (req.method.as_str(), clean_path) {
        ("GET", "/health" | "/v1/health") => {
            let body = serde_json::to_vec(&mgr.snapshot()).unwrap_or_else(|_| b"{}".to_vec());
            let _ = write_http_response(&mut stream, 200, "OK", "application/json", &body).await;
        }
        ("GET", "/v1/models" | "/models") => {
            let active_name = {
                let inner = mgr.inner.lock().unwrap_or_else(|e| e.into_inner());
                if !inner.loaded_model_name.is_empty() {
                    inner.loaded_model_name.clone()
                } else {
                    inner.settings.active_model_id.clone()
                }
            };
            let mut list = vec![json!({ "id": LOCAL_MODEL_ID, "object": "model" })];
            if !active_name.is_empty() && active_name != LOCAL_MODEL_ID {
                list.push(json!({ "id": active_name, "object": "model" }));
            }
            let body = serde_json::to_vec(&json!({
                "object": "list",
                "data": list,
            }))
            .unwrap_or_default();
            let _ = write_http_response(&mut stream, 200, "OK", "application/json", &body).await;
        }
        ("POST", "/v1/session/exit" | "/session/exit") => {
            let body_pid = serde_json::from_slice::<Value>(&req.body)
                .ok()
                .and_then(|v| v.get("pid").and_then(Value::as_u64))
                .map(|p| p as u32);
            mgr.note_game_exit(body_pid.or(renpy_pid));
            let _ = write_http_response(&mut stream, 200, "OK", "application/json", br#"{"ok":true}"#)
                .await;
        }
        ("POST", "/v1/chat/completions" | "/chat/completions") => {
            let _usage = mgr.model_use.read().await;
            mgr.note_game_pid(renpy_pid);
            let _inflight = InFlightGuard::acquire(Arc::clone(&mgr));
            let started = Instant::now();

            let ready = {
                let _lock = mgr.lifecycle_lock.lock().await;
                mgr.ensure_child_ready_locked().await
            };
            let ready = match ready {
                Ok(r) => r,
                Err(err) => {
                    let msg = err.explain();
                    let body = serde_json::to_vec(&json!({
                        "error": { "message": msg, "type": "local_model_error" }
                    }))
                    .unwrap_or_default();
                    let _ = write_http_response(
                        &mut stream,
                        503,
                        "Service Unavailable",
                        "application/json",
                        &body,
                    )
                    .await;
                    return;
                }
            };

            let prepared_body = match prepare_local_chat_payload_for_engine_opts(
                &req.body,
                ready.engine,
                &ready.upstream_model_id,
                ready.disable_thinking,
                ready.preserve_upstream_sampling,
            ) {
                Ok(b) => b,
                Err(err) => {
                    let body = serde_json::to_vec(&json!({
                        "error": { "message": err.explain(), "type": "invalid_request_error" }
                    }))
                    .unwrap_or_default();
                    let _ = write_http_response(
                        &mut stream,
                        400,
                        "Bad Request",
                        "application/json",
                        &body,
                    )
                    .await;
                    return;
                }
            };

            let forward_url = format!(
                "http://127.0.0.1:{}/v1/chat/completions",
                ready.internal_port
            );

            match forward_chat_with_downgrade(
                &ready.client,
                &forward_url,
                prepared_body,
                ready.engine,
                &mgr,
            )
            .await
            {
                Ok((status, resp_bytes)) => {
                    finish_forwarded_response(&mgr, &mut stream, started, status, resp_bytes).await;
                }
                Err(msg) => {
                    mgr.push_log("error", msg.clone());
                    let body = serde_json::to_vec(&json!({
                        "error": { "message": msg, "type": "local_gateway_error" }
                    }))
                    .unwrap_or_default();
                    let _ = write_http_response(
                        &mut stream,
                        502,
                        "Bad Gateway",
                        "application/json",
                        &body,
                    )
                    .await;
                }
            }
        }
        _ => {
            let body = br#"{"error":{"message":"Not Found"}}"#;
            let _ = write_http_response(&mut stream, 404, "Not Found", "application/json", body)
                .await;
        }
    }
}

async fn finish_forwarded_response(
    mgr: &Arc<LocalModelManager>,
    stream: &mut TcpStream,
    started: Instant,
    status: reqwest::StatusCode,
    resp_bytes: Vec<u8>,
) {
    let code = status.as_u16();
    let reason = status.canonical_reason().unwrap_or("OK");
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let mut tps: Option<f64> = None;
    if status.is_success()
        && let Ok(parsed) = serde_json::from_slice::<Value>(&resp_bytes)
    {
        tps = parsed
            .get("timings")
            .and_then(|t| {
                t.get("predicted_per_second")
                    .or_else(|| t.get("tokens_per_second"))
                    .and_then(Value::as_f64)
                    .or_else(|| {
                        let decode_ms = t.get("decode_ms").and_then(Value::as_f64)?;
                        let tokens = parsed
                            .get("usage")
                            .and_then(|u| u.get("completion_tokens"))
                            .and_then(Value::as_u64)?;
                        if decode_ms > 1.0 && tokens > 0 {
                            Some(tokens as f64 / (decode_ms / 1000.0))
                        } else {
                            None
                        }
                    })
            })
            .or_else(|| {
                let tokens = parsed
                    .get("usage")
                    .and_then(|u| u.get("completion_tokens"))
                    .and_then(Value::as_u64)?;
                let secs = started.elapsed().as_secs_f64();
                if secs > 0.01 && tokens > 0 {
                    Some(tokens as f64 / secs)
                } else {
                    None
                }
            });
    }

    let snap = {
        let mut inner = mgr.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.total_requests += 1;
        inner.last_latency_ms = Some(elapsed_ms);
        if tps.is_some() {
            inner.last_tokens_per_sec = tps;
        }
        if !status.is_success() {
            let preview = String::from_utf8_lossy(&resp_bytes);
            push_log_locked(
                &mut inner,
                "error",
                format!(
                    "本地模型返回 HTTP {code}（{elapsed_ms} ms）：{}",
                    preview.chars().take(160).collect::<String>()
                ),
            );
        }
        build_snapshot(&inner)
    };
    mgr.emit_status(snap);

    let _ = write_http_response(stream, code, reason, "application/json", &resp_bytes).await;
}

async fn read_http_request(stream: &mut TcpStream) -> CoreResult<ParsedHttpRequest> {
    let mut buf = Vec::with_capacity(4096);
    let mut temp = [0u8; 4096];
    let header_end = loop {
        let n = tokio::time::timeout(Duration::from_secs(15), stream.read(&mut temp))
            .await
            .map_err(|_| CoreError::Other("read header timeout".into()))??;
        if n == 0 {
            return Err(CoreError::Other("unexpected eof".into()));
        }
        buf.extend_from_slice(&temp[..n]);
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        if buf.len() > MAX_HTTP_HEADER_BYTES {
            return Err(CoreError::Other("headers too large".into()));
        }
    };

    let header_text = std::str::from_utf8(&buf[..header_end])
        .map_err(|_| CoreError::Other("invalid header utf8".into()))?;
    let mut lines = header_text.split("\r\n");
    let request_line = lines
        .next()
        .ok_or_else(|| CoreError::Other("missing request line".into()))?;
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| CoreError::Other("missing method".into()))?
        .to_ascii_uppercase();
    let path = parts
        .next()
        .ok_or_else(|| CoreError::Other("missing path".into()))?
        .to_string();

    let mut headers = Map::new();
    let mut content_length: usize = 0;
    let mut is_chunked = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length"
                && let Ok(n) = val.parse::<usize>()
            {
                content_length = n;
            }
            if key == "transfer-encoding" && val.to_ascii_lowercase().contains("chunked") {
                is_chunked = true;
            }
            headers.insert(key, Value::String(val));
        }
    }

    if content_length > MAX_HTTP_BODY_BYTES {
        return Err(CoreError::Other("body too large".into()));
    }

    let mut body = buf[header_end + 4..].to_vec();
    if is_chunked {
        body = read_chunked_body(stream, body).await?;
    } else {
        while body.len() < content_length {
            let n = tokio::time::timeout(Duration::from_secs(30), stream.read(&mut temp))
                .await
                .map_err(|_| CoreError::Other("read body timeout".into()))??;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&temp[..n]);
            if body.len() > MAX_HTTP_BODY_BYTES {
                return Err(CoreError::Other("body too large".into()));
            }
        }
        body.truncate(content_length);
    }

    Ok(ParsedHttpRequest {
        method,
        path,
        headers,
        body,
    })
}

async fn read_chunked_body(stream: &mut TcpStream, mut raw: Vec<u8>) -> CoreResult<Vec<u8>> {
    let mut out = Vec::new();
    let mut temp = [0u8; 4096];
    let mut cursor = 0usize;

    loop {
        let crlf = loop {
            if let Some(rel) = raw[cursor..].windows(2).position(|w| w == b"\r\n") {
                break cursor + rel;
            }
            let n = tokio::time::timeout(Duration::from_secs(15), stream.read(&mut temp))
                .await
                .map_err(|_| CoreError::Other("chunked timeout".into()))??;
            if n == 0 {
                return Err(CoreError::Other("unexpected eof in chunked header".into()));
            }
            raw.extend_from_slice(&temp[..n]);
            if raw.len() > MAX_HTTP_BODY_BYTES {
                return Err(CoreError::Other("chunked body too large".into()));
            }
        };

        let size_line = std::str::from_utf8(&raw[cursor..crlf])
            .map_err(|_| CoreError::Other("invalid chunked size utf8".into()))?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let chunk_size = usize::from_str_radix(size_line, 16)
            .map_err(|_| CoreError::Other("invalid chunked size".into()))?;
        if chunk_size > MAX_HTTP_BODY_BYTES {
            return Err(CoreError::Other("chunked body too large".into()));
        }
        cursor = crlf
            .checked_add(2)
            .ok_or_else(|| CoreError::Other("chunked cursor overflow".into()))?;
        if chunk_size == 0 {
            break;
        }
        let end = cursor
            .checked_add(chunk_size)
            .ok_or_else(|| CoreError::Other("chunked size overflow".into()))?;
        let needed = end
            .checked_add(2)
            .ok_or_else(|| CoreError::Other("chunked size overflow".into()))?;
        if out.len().saturating_add(chunk_size) > MAX_HTTP_BODY_BYTES {
            return Err(CoreError::Other("chunked body too large".into()));
        }
        while raw.len() < needed {
            let n = tokio::time::timeout(Duration::from_secs(15), stream.read(&mut temp))
                .await
                .map_err(|_| CoreError::Other("chunked data timeout".into()))??;
            if n == 0 {
                return Err(CoreError::Other("unexpected eof in chunked body".into()));
            }
            raw.extend_from_slice(&temp[..n]);
            if raw.len() > MAX_HTTP_BODY_BYTES + 4096 {
                return Err(CoreError::Other("chunked body too large".into()));
            }
        }
        if &raw[end..needed] != b"\r\n" {
            return Err(CoreError::Other("missing chunked trailing CRLF".into()));
        }
        out.extend_from_slice(&raw[cursor..end]);
        cursor = needed;
    }
    Ok(out)
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn write_http_response(
    stream: &mut TcpStream,
    code: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {content_type}; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await
}

/// 向上游推理服务转发 `/v1/chat/completions`；若上游因关闭 grammar 等原因拒绝当前 `response_format`
/// 并返回 400，则按 `json_schema -> json_object -> 移除 response_format` 逐步降级重试。
async fn forward_chat_with_downgrade(
    client: &reqwest::Client,
    forward_url: &str,
    prepared_body: Vec<u8>,
    engine: LocalEngineKind,
    mgr: &LocalModelManager,
) -> Result<(reqwest::StatusCode, Vec<u8>), String> {
    // 三种 response_format 是同一次翻译；重试只能使用这一批剩余的时间。
    let timeout_secs = match engine {
        LocalEngineKind::LlamaCpp => 180,
        LocalEngineKind::Basalt | LocalEngineKind::Strata => MOE_STARTUP_TIMEOUT_SECS,
    };
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let mut current_body = prepared_body;
    loop {
        let remaining = deadline.checked_duration_since(Instant::now())
            .ok_or_else(|| format!("本地 {} 翻译超时。", engine.short_name()))?;
        let resp = client
            .post(forward_url)
            .timeout(remaining)
            .header("Content-Type", "application/json")
            .body(current_body.clone())
            .send()
            .await
            .map_err(|err| format!("连接本地 {} 服务失败：{err}", engine.short_name()))?;
        let status = resp.status();
        let resp_bytes = resp
            .bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|err| format!("读取本地 {} 响应失败：{err}", engine.short_name()))?;

        let resp_lower = String::from_utf8_lossy(&resp_bytes).to_ascii_lowercase();
        let should_downgrade = status == reqwest::StatusCode::BAD_REQUEST
            && (resp_lower.contains("grammar")
                || resp_lower.contains("response_format")
                || resp_lower.contains("json_schema")
                || resp_lower.contains("json_object"));
        if should_downgrade
            && let Some(fallback_body) = downgrade_response_format_payload(&current_body)
        {
            mgr.push_log(
                "warning",
                format!(
                    "{} 不支持当前 response_format 约束，已自动降级重试。",
                    engine.short_name()
                ),
            );
            current_body = fallback_body;
            continue;
        }
        return Ok((status, resp_bytes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_model::catalog::fallback_local_catalog;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn basalt_registry_ready_still_requires_a_usable_slot() {
        let failed = json!({"id":"first", "status":{"value":"failed", "error":"out of memory"}});
        let mut frame = json!({"startup":{"state":"ready","failed":[]}, "models":[failed]});
        assert!(basalt_available_model(&frame, "first").unwrap_err().explain().contains("out of memory"));
        frame["models"].as_array_mut().unwrap().push(json!({"id":"second","status":{"value":"unloaded"}}));
        assert_eq!(basalt_available_model(&frame, "first").unwrap(), Some("second"));
        frame["models"][1]["status"]["value"] = json!("loading");
        assert_eq!(basalt_available_model(&frame, "first").unwrap(), None);
    }

    fn test_default_settings() -> LocalModelSettings {
        serde_json::from_str("{}").unwrap()
    }

    #[tokio::test]
    async fn active_reimport_waits_for_requests_but_unrelated_import_does_not() {
        let mut settings = test_default_settings();
        settings.active_model_id = "fixture".into();
        settings.enabled = true;
        let mgr = LocalModelManager::new(settings.clone(), fallback_local_catalog(), PathBuf::from("."));
        {
            let mut inner = mgr.inner.lock().unwrap();
            inner.gateway_listening = true;
            inner.phase = "error".into();
            inner.last_error = "old profile".into();
        }
        let usage = mgr.model_use.read().await;
        mgr.apply_settings_after_import(settings.clone(), Some("other")).await.unwrap();
        assert_eq!(mgr.snapshot().phase, "error");
        let update = mgr.apply_settings_after_import(settings, Some("fixture"));
        tokio::pin!(update);
        assert!(tokio::time::timeout(Duration::from_millis(10), &mut update).await.is_err());
        drop(usage);
        let snap = update.await.unwrap();
        assert_eq!(snap.phase, "standby");
        assert!(snap.last_error.is_empty());
    }

    #[test]
    fn strata_launch_selects_inference_for_both_entrypoints_and_retry() {
        for (cli, retry, expected) in [
            (false, false, vec!["--engine", "strata", "--config", "model.json"]),
            (false, true, vec!["--engine", "strata", "--profile", "model.json"]),
            (true, false, vec!["serve", "--engine", "strata", "--profile", "model.json"]),
        ] {
            let mut cmd = Command::new("python");
            set_strata_profile_args(&mut cmd, cli, retry, Path::new("model.json"));
            assert_eq!(cmd.get_args().collect::<Vec<_>>(), expected);
        }
    }

    #[test]
    fn strata_lazy_readiness_and_key_selection() {
        let idle = json!({"status":"ok", "service":"strata", "loaded":false});
        assert!(strata_ready(&idle, true).unwrap());
        assert!(!strata_ready(&idle, false).unwrap());
        assert!(!strata_ready(&json!({"status":"loading"}), true).unwrap());
        assert!(strata_ready(&json!({"status":"failed"}), true).is_err());
        assert!(!strata_ready(&json!({}), true).unwrap());

        let profile = json!({"api_key":["a,b", "c"], "api_keys":{"limited":{}}});
        for (env, expected) in [(None, "Bearer a,b"), (Some(" env1,env2 "), "Bearer env1")] {
            let header = strata_authorization(&profile, env).unwrap().unwrap();
            assert_eq!(header, expected);
            assert!(header.is_sensitive());
        }
        assert!(strata_authorization(&profile, Some("none")).unwrap().is_none());
        let policy_only = json!({"api_keys":{"limited": {}}});
        assert_eq!(strata_authorization(&policy_only, None).unwrap().unwrap(), "Bearer limited");
    }

    #[test]
    fn basalt_stdout_diagnostics_and_sm120_guard() {
        let settings = test_default_settings();
        let mgr = LocalModelManager::new(
            settings,
            fallback_local_catalog(),
            PathBuf::from("."),
        );

        // Basalt 的 [server] error: 与 basalt crash: 输出在 stdout（is_stderr = false），必须被捕获且标为 error。
        mgr.ingest_engine_line(
            LocalEngineKind::Basalt,
            "[server] error: failed to open model weights",
            false,
        );
        {
            let inner = mgr.inner.lock().unwrap();
            assert_eq!(
                inner.last_stderr_diag,
                "[server] error: failed to open model weights"
            );
            let last_log = inner.logs.back().unwrap();
            assert_eq!(last_log.level, "error");
        }

        // 普通信息行提及 sm_120 不应误判为显卡架构不兼容错误。
        mgr.clear_logs();
        {
            let mut inner = mgr.inner.lock().unwrap();
            inner.last_stderr_diag.clear();
        }
        mgr.ingest_engine_line(
            LocalEngineKind::Basalt,
            "CUDA backend initialized on target sm_120",
            false,
        );
        {
            let inner = mgr.inner.lock().unwrap();
            assert!(inner.last_stderr_diag.is_empty());
            assert_eq!(inner.logs.back().unwrap().level, "info");
        }

        // 真正的不兼容提示应被转译为中文诊断。
        mgr.ingest_engine_line(
            LocalEngineKind::Basalt,
            "fatal: this build requires sm_120 (Blackwell)",
            true,
        );
        {
            let inner = mgr.inner.lock().unwrap();
            assert!(inner.last_stderr_diag.contains("Blackwell"));
        }
    }

    #[test]
    fn mock_http_two_step_response_format_downgrade_and_model_resolution() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let check = |engine| async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let attempts = Arc::new(AtomicUsize::new(0));
            let attempts_srv = Arc::clone(&attempts);

            let server_task = tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else {
                        break;
                    };
                    let Ok(req) = read_http_request(&mut sock).await else {
                        continue;
                    };
                    let expected = (engine == LocalEngineKind::Strata).then_some("Bearer test-key");
                    assert_eq!(req.headers.get("authorization").and_then(Value::as_str), expected);
                    if req.method == "GET" && req.path == "/v1/models" {
                        let body = br#"{"object":"list","data":[{"id":"Qwen4-35B-NVFP4"}]}"#;
                        let _ = write_http_response(&mut sock, 200, "OK", "application/json", body)
                            .await;
                        continue;
                    }
                    if req.method == "POST" && req.path == "/v1/chat/completions" {
                        let step = attempts_srv.fetch_add(1, Ordering::SeqCst) + 1;
                        let body_val: Value = serde_json::from_slice(&req.body).unwrap();
                        let rf_type = body_val
                            .get("response_format")
                            .and_then(|v| v.get("type"))
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        match step {
                            1 => {
                                assert_eq!(rf_type.as_deref(), Some("json_schema"));
                                let err_body =
                                    br#"{"error":{"message":"json_schema requires grammar"}}"#;
                                let _ = write_http_response(
                                    &mut sock,
                                    400,
                                    "Bad Request",
                                    "application/json",
                                    err_body,
                                )
                                .await;
                            }
                            2 => {
                                assert_eq!(rf_type.as_deref(), Some("json_object"));
                                let err_body =
                                    br#"{"error":{"message":"json_object requires grammar"}}"#;
                                let _ = write_http_response(
                                    &mut sock,
                                    400,
                                    "Bad Request",
                                    "application/json",
                                    err_body,
                                )
                                .await;
                            }
                            _ => {
                                assert!(rf_type.is_none());
                                assert_eq!(body_val["model"], "Qwen4-35B-NVFP4");
                                let ok_body = r#"{"choices":[{"message":{"content":"{\"translations\":[\"你好\"]}"}}]}"#.as_bytes();
                                let _ = write_http_response(
                                    &mut sock,
                                    200,
                                    "OK",
                                    "application/json",
                                    ok_body,
                                )
                                .await;
                                break;
                            }
                        }
                    }
                }
            });

            let authorization = if engine == LocalEngineKind::Strata {
                strata_authorization(&json!({"api_key":"test-key"}), None).unwrap()
            } else {
                None
            };
            let client = upstream_client(authorization).unwrap();

            // 1. 验证 resolve_upstream_model_id 从 /v1/models 回退解析模型名
            let models_url = format!("http://127.0.0.1:{port}/v1/models");
            let resolved =
                resolve_upstream_model_id(&client, &models_url, None, "fallback-model").await;
            assert_eq!(resolved, "Qwen4-35B-NVFP4");

            // 2. 验证两级降级：json_schema (400) -> json_object (400) -> 无 response_format (200)
            let raw_req = serde_json::to_vec(&json!({
                "model": LOCAL_MODEL_ID,
                "messages": [
                    { "role": "system", "content": "Return JSON with {\"translations\":[...]}" },
                    { "role": "user", "content": "{\"texts\":[\"Hello\"]}" }
                ],
                "response_format": { "type": "json_object" }
            }))
            .unwrap();
            let prepared = prepare_local_chat_payload_for_engine_opts(
                &raw_req,
                engine,
                &resolved,
                true,
                true,
            )
            .unwrap();
            let mgr = LocalModelManager::new(
                test_default_settings(),
                fallback_local_catalog(),
                PathBuf::from("."),
            );
            let forward_url = format!("http://127.0.0.1:{port}/v1/chat/completions");
            let (status, resp_bytes) = forward_chat_with_downgrade(
                &client,
                &forward_url,
                prepared,
                engine,
                &mgr,
            )
            .await
            .unwrap();
            assert_eq!(status.as_u16(), 200);
            assert_eq!(attempts.load(Ordering::SeqCst), 3);
            assert!(String::from_utf8_lossy(&resp_bytes).contains("你好"));

            server_task.await.unwrap();
        };
        rt.block_on(check(LocalEngineKind::Basalt));
        rt.block_on(check(LocalEngineKind::Strata));
    }
}
