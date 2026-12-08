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
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::task::JoinHandle as TokioJoinHandle;

use crate::{CoreError, CoreResult};

use super::catalog::LocalModelCatalog;
use super::download::inspect_runtime;
use super::job_object::{ChildJobObject, is_pid_alive_with_time, process_creation_time};
use super::{LOCAL_MODEL_ID, LocalModelSettings, PresetModelPaths, RuntimeBackend, validate_gguf_file};

const MAX_LOG_ENTRIES: usize = 400;
const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;
const MAX_HTTP_BODY_BYTES: usize = 4 * 1024 * 1024;
const SERVER_STARTUP_TIMEOUT_SECS: u64 = 90;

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
    id: String,
    name: String,
    path: PathBuf,
    disable_thinking: bool,
}

struct RunningChild {
    child: Child,
    internal_port: u16,
    disable_thinking: bool,
    _job: Option<ChildJobObject>,
    stderr_reader: Option<StdJoinHandle<()>>,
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

        let engine_config_changed = prev.active_model_id != next.active_model_id
            || prev.backend != next.backend
            || prev.ctx_size != next.ctx_size
            || prev.gpu_layers != next.gpu_layers
            || prev.disable_thinking != next.disable_thinking
            || prev.custom_server_path != next.custom_server_path
            || prev.models_dir != next.models_dir
            || prev.runtime_dir != next.runtime_dir;

        if engine_config_changed && self.has_running_child() {
            self.stop_child_locked("模型或运行参数已调整，已卸载旧实例（下次请求将按新配置加载）。");
        }

        let snap = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if !self.has_running_child() && inner.phase != "error" {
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
        let active_id = inner.settings.active_model_id.trim();
        if active_id.is_empty() {
            return Err(CoreError::user(
                "尚未选择本地模型，请先在「本地模型」页面下载或选择一个 GGUF 模型。",
            ));
        }

        if let Some(preset) = inner.catalog.models.iter().find(|m| m.id == active_id) {
            let files = PresetModelPaths::new(
                &inner.settings.models_root(), &self.default_models_dir, &preset.filename,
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
                id: preset.id.clone(),
                name: preset.name.clone(),
                path: path.to_path_buf(),
                disable_thinking: inner.settings.disable_thinking && preset.disable_thinking,
            });
        }

        if let Some(custom) = inner.settings.custom_models.iter().find(|m| m.id == active_id) {
            let path = PathBuf::from(&custom.path);
            validate_gguf_file(&path)?;
            return Ok(ActiveModelSpec {
                id: custom.id.clone(),
                name: custom.name.clone(),
                path,
                disable_thinking: inner.settings.disable_thinking && custom.disable_thinking,
            });
        }

        Err(CoreError::user(
            "当前选中的本地模型已不存在，请重新选择可用模型。",
        ))
    }

    async fn ensure_child_ready_locked(self: &Arc<Self>) -> CoreResult<(u16, bool)> {
        if self.shutting_down.load(Ordering::SeqCst) {
            return Err(CoreError::user("管理器正在退出，已取消本地模型加载。"));
        }
        let (settings, runtime_status) = {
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
                    return Ok((running.internal_port, running.disable_thinking));
                }
                *c_guard = None;
            }
        }

        let spec = self.resolve_active_model()?;

        if !runtime_status.installed {
            let msg = if runtime_status.is_custom_path {
                format!(
                    "已指定的 llama-server.exe 不存在或不可用：{}。请在「本地模型」页重新选择 llama.cpp 文件夹，或改用软件托管引擎。",
                    runtime_status.server_path
                )
            } else {
                format!(
                    "尚未安装 {} 推理引擎（llama-server.exe），请先在「本地模型」页点击下载引擎，或选择已有 llama.cpp 文件夹。",
                    settings.backend.display_name()
                )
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
            push_log_locked(
                &mut inner,
                "info",
                format!(
                    "正在加载本地模型「{}」（{}）…",
                    spec.name,
                    settings.backend.display_name()
                ),
            );
        }
        self.emit_status(self.snapshot());

        // 首次尝试带 --reasoning-budget 0（对 Qwen3/3.5 关闭思考）；若用户使用旧版自定义 llama-server 不支持该参数则自动回退重试。
        let first = self
            .spawn_and_wait_llama_server(
                &runtime_status.server_path,
                &spec,
                &settings,
                spec.disable_thinking,
            )
            .await;

        let result = match first {
            Ok(port) => Ok(port),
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
                    } else {
                        Err(err)
                    }
                }
            }
        };

        // 启动等待结束后再次核对是否已被关闭或正在退出，防止留下孤儿 llama-server 进程。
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

        match result {
            Ok(internal_port) => {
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
                        format!("本地模型「{}」加载完成，已就绪。", spec.name),
                    );
                    build_snapshot(&inner)
                };
                self.emit_status(snap);
                Ok((internal_port, spec.disable_thinking))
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

        let mut child = cmd
            .spawn()
            .map_err(|e| CoreError::user(format!("启动 llama-server.exe 失败：{e}")))?;

        let job = ChildJobObject::new();
        if let Some(ref j) = job
            && !j.assign_pid(child.id())
        {
            self.push_log(
                "warning",
                "未能将 llama-server.exe 绑定到系统作业对象，请勿强杀管理器以免残留进程。",
            );
        }

        if let Some(stdout) = child.stdout.take() {
            let mgr = Arc::clone(self);
            std::thread::spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        mgr.ingest_engine_line(trimmed, false);
                    }
                }
            });
        }
        let stderr_reader = child.stderr.take().map(|stderr| {
            let mgr = Arc::clone(self);
            std::thread::spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        mgr.ingest_engine_line(trimmed, true);
                    }
                }
            })
        });

        if self.shutting_down.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CoreError::user("管理器正在退出，已取消本地模型加载。"));
        }

        {
            let mut c_guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
            *c_guard = Some(RunningChild {
                child,
                internal_port,
                disable_thinking: spec.disable_thinking,
                _job: job,
                stderr_reader,
            });
        }

        let health_url = format!("http://127.0.0.1:{internal_port}/health");
        // 本机健康检查必须禁用系统代理，防止 Clash/v2rayN 等全局代理劫持 127.0.0.1。
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()?;
        let deadline = Instant::now() + Duration::from_secs(SERVER_STARTUP_TIMEOUT_SECS);

        while Instant::now() < deadline {
            if self.shutting_down.load(Ordering::SeqCst) {
                return Err(CoreError::user("管理器正在退出，已停止本地模型。"));
            }

            // 严格遵守全局锁序：先在 child 锁内取出已退出子进程并释放 child 锁，再等待 stderr 读取线程并锁 inner。
            let exited_info = {
                let mut c_guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
                let status = match c_guard.as_mut() {
                    Some(running) => running.child.try_wait().ok().flatten(),
                    None => return Err(CoreError::user("本地引擎已停止。")),
                };
                status.map(|st| {
                    let reader = c_guard.take().and_then(|r| r.stderr_reader);
                    (st, reader)
                })
            };

            if let Some((status, reader)) = exited_info {
                if let Some(handle) = reader {
                    let _ = tokio::task::spawn_blocking(move || {
                        let _ = handle.join();
                    })
                    .await;
                }
                let diag = self
                    .inner
                    .lock()
                    .map(|g| g.last_stderr_diag.clone())
                    .unwrap_or_default();
                let detail = if diag.is_empty() {
                    format!(
                        "本地模型启动失败（退出码 {:?}），请查看下方日志。",
                        status.code()
                    )
                } else {
                    diag
                };
                return Err(CoreError::user(detail));
            }

            if let Ok(resp) = client.get(&health_url).send().await
                && resp.status().is_success()
            {
                return Ok(internal_port);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }

        Err(CoreError::user(
            "本地模型加载超时（90 秒内未就绪），可能是模型过大或磁盘读取较慢。",
        ))
    }

    fn ingest_engine_line(&self, line: &str, is_stderr: bool) {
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
            Some("CUDA 运行库缺失或显卡驱动不兼容：建议切回默认的 Vulkan 后端。")
        } else if lower.contains("invalid magic") || lower.contains("failed to load model") {
            Some("无法加载模型文件：GGUF 文件可能不完整、损坏或与当前引擎版本不兼容。")
        } else if lower.contains("reasoning-budget") || lower.contains("unknown argument") {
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
            let level = if is_stderr && (lower.contains("error") || lower.contains("failed")) {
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
            push_log_locked(&mut inner, level, format!("[llama-server] {clipped}"));
        }
    }

    fn stop_child_locked(&self, reason: &str) {
        let stopped_any = {
            let mut c_guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(mut running) = c_guard.take() {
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

/// 对发往 llama-server 的聊天请求做本地小模型稳健性增强：
/// - 将 json_object 升级为针对 {"translations":[...]} 的严格 json_schema（触发 GBNF 语法约束，杜绝坏 JSON）
/// - 注入温和的 repeat_penalty（1.08）抑制视觉小说拟声词复读死循环
/// - 剥离不兼容的云端 thinking 对象，并在需要时显式关闭 chat_template 思考模式
pub fn prepare_local_chat_payload(raw_body: &[u8], disable_thinking: bool) -> CoreResult<Vec<u8>> {
    let mut val: Value = serde_json::from_slice(raw_body)
        .map_err(|_| CoreError::user("本地网关收到无效的 JSON 请求体。"))?;
    let Some(obj) = val.as_object_mut() else {
        return Err(CoreError::user("本地网关请求体必须是 JSON 对象。"));
    };

    obj.remove("thinking");
    if disable_thinking {
        obj.insert(
            "chat_template_kwargs".into(),
            json!({ "enable_thinking": false }),
        );
    }

    if !obj.contains_key("repeat_penalty") {
        obj.insert("repeat_penalty".into(), json!(1.08));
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
            mgr.note_game_pid(renpy_pid);
            let _inflight = InFlightGuard::acquire(Arc::clone(&mgr));
            let started = Instant::now();

            let ready = {
                let _lock = mgr.lifecycle_lock.lock().await;
                mgr.ensure_child_ready_locked().await
            };
            let (internal_port, disable_thinking) = match ready {
                Ok(pair) => pair,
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

            let prepared_body = match prepare_local_chat_payload(&req.body, disable_thinking) {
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

            let forward_url = format!("http://127.0.0.1:{internal_port}/v1/chat/completions");
            // 禁用系统代理，避免全局代理软件拦截发往内部 llama-server 的回环请求。
            let client = match reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(180))
                .build()
            {
                Ok(c) => c,
                Err(err) => {
                    let body = serde_json::to_vec(&json!({
                        "error": { "message": format!("本地转发客户端初始化失败：{err}") }
                    }))
                    .unwrap_or_default();
                    let _ = write_http_response(
                        &mut stream,
                        500,
                        "Internal Server Error",
                        "application/json",
                        &body,
                    )
                    .await;
                    return;
                }
            };

            match client
                .post(&forward_url)
                .header("Content-Type", "application/json")
                .body(prepared_body)
                .send()
                .await
            {
                Ok(resp) => {
                    let status = resp.status();
                    let code = status.as_u16();
                    let reason = status.canonical_reason().unwrap_or("OK");
                    let resp_bytes = match resp.bytes().await {
                        Ok(b) => b,
                        Err(err) => {
                            let msg = format!("读取本地 llama-server 响应失败：{err}");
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
                            return;
                        }
                    };
                    let elapsed_ms = started.elapsed().as_millis() as u64;

                    let mut tps: Option<f64> = None;
                    if status.is_success()
                        && let Ok(parsed) = serde_json::from_slice::<Value>(&resp_bytes)
                    {
                        tps = parsed
                            .get("timings")
                            .and_then(|t| t.get("predicted_per_second"))
                            .and_then(Value::as_f64)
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

                    let _ = write_http_response(
                        &mut stream,
                        code,
                        reason,
                        "application/json",
                        &resp_bytes,
                    )
                    .await;
                }
                Err(err) => {
                    let msg = format!("连接本地 llama-server 失败：{err}");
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
