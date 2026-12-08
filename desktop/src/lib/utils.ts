import { clsx, type ClassValue } from 'clsx';
import { twMerge } from 'tailwind-merge';
import type { Provider, ProviderCatalog } from './types';

export function cn(...inputs: ClassValue[]): string {
  return twMerge(clsx(inputs));
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function isLocalGatewayUrl(rawUrl: string, port: number): boolean {
  const trimmed = rawUrl.trim().replace(/\/+$/, '');
  if (!trimmed) return false;
  try {
    const parsed = new URL(trimmed);
    const host = parsed.hostname.toLowerCase();
    return (
      parsed.protocol === 'http:' &&
      (host === '127.0.0.1' || host === 'localhost') &&
      Number(parsed.port) === port
    );
  } catch {
    return false;
  }
}

export function formatTimeStamp(date = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

export function extractGameName(root: string): string {
  const trimmed = root.trim().replace(/[\\/]+$/, '');
  if (!trimmed) return '';
  const parts = trimmed.split(/[\\/]/);
  return parts[parts.length - 1] || trimmed;
}

export function samePathIgnoreCase(a: string, b: string): boolean {
  const norm = (s: string) =>
    s.trim().replace(/^"+|"+$/g, '').replace(/\//g, '\\').replace(/\\+$/, '').toLowerCase();
  const na = norm(a);
  const nb = norm(b);
  return na.length > 0 && na === nb;
}

/**
 * 归一化 API 地址用于服务商预设匹配：
 * 用户填写到 /chat/completions、/messages 或多加 /v1 时仍能正确识别对应服务商与预设模型。
 */
function canonicalApiOriginPath(rawUrl: string): { exact: string; baseWithoutV1: string } {
  let u = rawUrl.trim().replace(/\/+$/, '').toLowerCase();
  for (const suffix of ['/chat/completions', '/messages', '/models']) {
    if (u.endsWith(suffix)) {
      u = u.slice(0, -suffix.length).replace(/\/+$/, '');
      break;
    }
  }
  const baseWithoutV1 = u.endsWith('/v1') ? u.slice(0, -3).replace(/\/+$/, '') : u;
  return { exact: u, baseWithoutV1 };
}

export function findProviderByUrl(
  catalog: ProviderCatalog,
  baseUrl: string
): Provider | null {
  const target = canonicalApiOriginPath(baseUrl);
  if (!target.exact) return null;

  for (const item of catalog.items) {
    if (!item.url) continue;
    const cand = canonicalApiOriginPath(item.url);
    if (cand.exact === target.exact) {
      return item;
    }
  }
  for (const item of catalog.items) {
    if (!item.url) continue;
    const cand = canonicalApiOriginPath(item.url);
    if (cand.baseWithoutV1 && cand.baseWithoutV1 === target.baseWithoutV1) {
      return item;
    }
  }
  return null;
}

export interface ProviderSpecialRules {
  ignoresTemperature: boolean;
  ignoresThinkingToggle: boolean;
  temperatureHint?: string;
  thinkingHint?: string;
}

/** 与后端 api.rs / zz_live_translator.rpy 服务商协议特殊处理规则严格对齐。 */
export function detectProviderRules(baseUrl: string): ProviderSpecialRules {
  const raw = baseUrl.trim();
  if (!raw) {
    return { ignoresTemperature: false, ignoresThinkingToggle: false };
  }
  let host = '';
  try {
    host = new URL(raw).hostname.toLowerCase();
  } catch {
    return { ignoresTemperature: false, ignoresThinkingToggle: false };
  }

  if (host === 'api.openai.com') {
    return {
      ignoresTemperature: true,
      ignoresThinkingToggle: true,
      temperatureHint: '当前为 OpenAI 官方接口，请求时会自动忽略温度参数以兼容各代模型',
      thinkingHint: 'OpenAI 官方接口自动改用 max_completion_tokens 且不发送 thinking 字段',
    };
  }
  if (host === 'api.anthropic.com') {
    return {
      ignoresTemperature: true,
      ignoresThinkingToggle: false,
      temperatureHint: 'Anthropic Claude 官方接口不发送温度参数（当前模型拒绝非默认值）',
      thinkingHint: 'Claude 关闭思考时发送 effort: low 降低开销，开启后恢复默认深度',
    };
  }
  return { ignoresTemperature: false, ignoresThinkingToggle: false };
}

/**
 * 与后端 crates/core/src/regex_check.rs 完全一致的基础正则子集校验：
 * 提前在前端列表编辑器中标出不支持的转义或量词，避免点击保存时才弹窗报错。
 */
export function validateSkipPatternClient(pattern: string): string | null {
  if (!pattern.trim()) {
    return '规则不能为空白字符串';
  }
  const chars = Array.from(pattern);
  let inClass = false;
  let i = 0;

  const isValidQuantifier = (inner: string): boolean => {
    const parts = inner.split(',');
    if (parts.length > 2) return false;
    const first = parts[0] ?? '';
    if (!first || !/^\d+$/.test(first)) return false;
    if (parts.length === 1) return true;
    const second = parts[1] ?? '';
    return second === '' || /^\d+$/.test(second);
  };

  while (i < chars.length) {
    const ch = chars[i];
    if (ch === '\\' && i + 1 < chars.length) {
      i += 1;
      const escaped = chars[i];
      if (/^[A-Za-z0-9]$/.test(escaped) && !'dDsSwWbBAnrtfav'.includes(escaped)) {
        return `不支持扩展转义或反向引用 \\${escaped}（仅支持常用字符转义与字符类）`;
      }
      i += 1;
      continue;
    }
    if (ch === '[') {
      if (inClass) {
        return '不支持嵌套字符类，字面量方括号请使用 \\[ 转义';
      }
      inClass = true;
    } else if (ch === ']') {
      inClass = false;
    } else if (!inClass && ch === '{') {
      const rest = chars.slice(i + 1);
      const relEnd = rest.indexOf('}');
      const valid =
        relEnd >= 0 && isValidQuantifier(rest.slice(0, relEnd).join(''));
      if (!valid) {
        return '次数限定请用 {n}、{n,} 或 {n,m}；字面量花括号请用 \\{ 转义';
      }
      i = i + 1 + relEnd;
    } else if (
      !inClass &&
      ch === '(' &&
      i + 1 < chars.length &&
      chars[i + 1] === '?' &&
      (i + 2 >= chars.length || chars[i + 2] !== ':')
    ) {
      return '仅支持普通组 (...) 与非捕获组 (?:...)，不支持命名组或前后查找';
    }
    i += 1;
  }

  if (inClass) {
    return '字符类 [ 缺少闭合的 ]';
  }

  try {
    // 兼容 Python \A 锚点在 JS RegExp 下预检时替换为 ^
    new RegExp(pattern.replace(/\\A/g, '^'));
  } catch {
    return '正则表达式语法无效（请检查括号或转义符）';
  }
  return null;
}
